//! Bounded SH7604 behavior used by the CPS-3 main CPU.
//!
//! This module models only the byte-wide CCR used by the observed boot path, the WTCNT
//! counter/control register, the FMR/SBYCR register pair, the bounded DMAC and BSC register blocks,
//! the ICR external-IRL vector-mode boundary, the IPRB/VCRA-VCRD retain window, the FRT retain window, and the fixed A5 readback window with discarded
//! writes. It does not create a cache, a cache data array, asynchronous DMA scheduling, bus timing
//! effects, a refresh timer, NMI input, on-chip interrupt priorities, external-vector data,
//! clock-rate changes, module stopping, or any other SH7604 internal peripheral.

mod bsc;
mod dmac;
mod frt;
mod intc;

pub(crate) use bsc::Cps3Sh7604Bsc;
pub use bsc::{
    CPS3_SH7604_BCR1_ADDRESS, CPS3_SH7604_BCR2_ADDRESS, CPS3_SH7604_BSC_END_EXCLUSIVE_ADDRESS,
    CPS3_SH7604_BSC_REGISTER_WIDTH_BYTES, CPS3_SH7604_MCR_ADDRESS, CPS3_SH7604_RTCNT_ADDRESS,
    CPS3_SH7604_RTCOR_ADDRESS, CPS3_SH7604_RTCSR_ADDRESS, CPS3_SH7604_WCR_ADDRESS,
    Cps3Sh7604BscState,
};
pub use dmac::{
    CPS3_SH7604_DMAC_ADDRESS_MASK, CPS3_SH7604_DMAC_CHANNEL_COUNT, CPS3_SH7604_DMAC_CHCR0_ADDRESS,
    CPS3_SH7604_DMAC_CHCR1_ADDRESS, CPS3_SH7604_DMAC_DAR0_ADDRESS, CPS3_SH7604_DMAC_DAR1_ADDRESS,
    CPS3_SH7604_DMAC_DMAOR_ADDRESS, CPS3_SH7604_DMAC_DRCR0_ADDRESS, CPS3_SH7604_DMAC_DRCR1_ADDRESS,
    CPS3_SH7604_DMAC_MAX_SYNCHRONOUS_TRANSFER_BYTES, CPS3_SH7604_DMAC_REGISTER_WIDTH_BYTES,
    CPS3_SH7604_DMAC_SAR0_ADDRESS, CPS3_SH7604_DMAC_SAR1_ADDRESS, CPS3_SH7604_DMAC_TCR0_ADDRESS,
    CPS3_SH7604_DMAC_TCR1_ADDRESS, CPS3_SH7604_DMAC_VCRDMA0_ADDRESS,
    CPS3_SH7604_DMAC_VCRDMA1_ADDRESS, CPS3_SH7604_DMAC_ZERO_TCR_TRANSFER_COUNT,
    Cps3Sh7604DmacChannelState, Cps3Sh7604DmacState,
};
pub(crate) use dmac::{
    Cps3Sh7604Dmac, Cps3Sh7604DmacPlanError, Cps3Sh7604DmacTransferPlan,
    Cps3Sh7604DmacTransferRequest,
};
pub(crate) use frt::Cps3Sh7604Frt;
pub use frt::{
    CPS3_SH7604_FRT_END_EXCLUSIVE_ADDRESS, CPS3_SH7604_FRT_FICR_ADDRESS,
    CPS3_SH7604_FRT_FRC_ADDRESS, CPS3_SH7604_FRT_FTCSR_ADDRESS, CPS3_SH7604_FRT_OCR_ADDRESS,
    CPS3_SH7604_FRT_TCR_ADDRESS, CPS3_SH7604_FRT_TIER_ADDRESS, CPS3_SH7604_FRT_TOCR_ADDRESS,
    Cps3Sh7604FrtState,
};
pub use intc::{
    CPS3_SH7604_INTC_ICR_ADDRESS, CPS3_SH7604_INTC_ICR_WIDTH_BYTES, CPS3_SH7604_INTC_IPRB_ADDRESS,
    CPS3_SH7604_INTC_IPRB_VCR_END_EXCLUSIVE_ADDRESS, CPS3_SH7604_INTC_VCRA_ADDRESS,
    CPS3_SH7604_INTC_VCRB_ADDRESS, CPS3_SH7604_INTC_VCRC_ADDRESS, CPS3_SH7604_INTC_VCRD_ADDRESS,
    Cps3Sh7604IntcState,
};
pub(crate) use intc::{Cps3Sh7604Intc, Cps3Sh7604InterruptResolution};

/// First address in the fixed SH7604 A5 readback window used by the CPS-3 main CPU.
pub const CPS3_SH7604_A5_WINDOW_BASE_ADDRESS: u32 = 0x4000_0000;
/// First address after the fixed SH7604 A5 readback window.
///
/// This boundary is also the start of the separately modeled CPS-3 cache-RAM staging segment.
pub const CPS3_SH7604_A5_WINDOW_END_EXCLUSIVE_ADDRESS: u32 = 0xc000_0000;

/// External-address mask shared by the SH7604 cached and cache-through windows.
pub const CPS3_SH7604_EXTERNAL_ADDRESS_MASK: u32 = 0xc7ff_ffff;
const CPS3_SH7604_EXTERNAL_ALIAS_END_EXCLUSIVE_ADDRESS: u32 = 0x4000_0000;

/// Resolves the SH7604 cached/cache-through aliases while preserving internal high addresses.
pub(crate) const fn sh7604_external_address(address: u32) -> u32 {
    if address < CPS3_SH7604_EXTERNAL_ALIAS_END_EXCLUSIVE_ADDRESS {
        address & CPS3_SH7604_EXTERNAL_ADDRESS_MASK
    } else {
        address
    }
}

/// SH7604 cache-control register address on the CPS-3 main CPU.
pub const CPS3_SH7604_CCR_ADDRESS: u32 = 0xffff_fe92;
/// CCR is a single byte register; adjacent high addresses remain unmapped by this segment.
pub const CPS3_SH7604_CCR_WIDTH_BYTES: u32 = 1;

/// SH7604 watchdog-timer counter/control register base address on the CPS-3 main CPU.
pub const CPS3_SH7604_WTCNT_ADDRESS: u32 = 0xffff_fe80;
/// WTCNT is a two-byte register; adjacent high addresses remain unmapped by this segment.
pub const CPS3_SH7604_WTCNT_WIDTH_BYTES: u32 = 2;

/// SH7604 frequency-multiplier and standby-control register-pair base address on the CPS-3 main CPU.
pub const CPS3_SH7604_FMR_SBYCR_ADDRESS: u32 = 0xffff_fe90;
/// FMR/SBYCR is a two-byte register pair: FMR occupies the high byte and SBYCR the low byte.
pub const CPS3_SH7604_FMR_SBYCR_WIDTH_BYTES: u32 = 2;

const CCR_READABLE_CONFIGURATION_MASK: u8 = 0xcf;
const CCR_PURGE_REQUEST_BIT: u8 = 0x10;
const A5_READBACK_VALUE: u32 = 0xa5a5_a5a5;
const WTCNT_STATUS_READBACK_BITS: u8 = 0x18;
const WTCNT_COUNTER_WRITE_SELECTOR: u8 = 0x5a;
const WTCNT_CONTROL_WRITE_SELECTOR: u8 = 0xa5;
const WTCNT_COUNTER_ENABLE_BIT: u8 = 0x20;
const WTCNT_OVERFLOW_BIT: u8 = 0x80;
const CPS3_SH7604_STARTUP_PROBE_ADDRESS: u32 = 0xffff_ff1e;
const CPS3_SH7604_STARTUP_HANDSHAKE_HIGH_ACKNOWLEDGE_ADDRESS: u32 = 0xffff_ff13;
const CPS3_SH7604_STARTUP_HANDSHAKE_LOW_ACKNOWLEDGE_ADDRESS: u32 = 0xffff_ff17;
const CPS3_SH7604_STARTUP_PROBE_READ_VALUE: u8 = 1;

pub(crate) fn sh7604_a5_readback_u8(address: u32) -> Option<u8> {
    a5_window_contains_span(address, 1).then_some(A5_READBACK_VALUE as u8)
}

pub(crate) fn sh7604_a5_readback_u16(address: u32) -> Option<u16> {
    a5_window_contains_span(address, 2).then_some(A5_READBACK_VALUE as u16)
}

pub(crate) fn sh7604_a5_readback_u32(address: u32) -> Option<u32> {
    a5_window_contains_span(address, 4).then_some(A5_READBACK_VALUE)
}

/// Bounded CPS-3 startup handshake observed through an isolated black-box oracle.
///
///
/// The SH7604 manual does not assign a documented register to the read address, while the write
/// address is a byte lane of a DIVU register whose narrow accesses are undefined by that manual.
/// This model is therefore strictly limited to the observed no-CD boot transaction pair. It does
/// not define generic reserved-address, DIVU, adjacent-lane, wider-read, or wider-write behavior.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
enum Cps3Sh7604StartupHandshakePhase {
    Ready,
    HighAcknowledged,
    Complete,
}

#[derive(Debug, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3Sh7604StartupHandshake {
    phase: Cps3Sh7604StartupHandshakePhase,
}

impl Default for Cps3Sh7604StartupHandshake {
    fn default() -> Self {
        Self {
            phase: Cps3Sh7604StartupHandshakePhase::Ready,
        }
    }
}

impl Cps3Sh7604StartupHandshake {
    pub(crate) const fn read_u8(&self, address: u32) -> Option<u8> {
        if address == CPS3_SH7604_STARTUP_PROBE_ADDRESS {
            Some(match self.phase {
                Cps3Sh7604StartupHandshakePhase::Ready => CPS3_SH7604_STARTUP_PROBE_READ_VALUE,
                Cps3Sh7604StartupHandshakePhase::HighAcknowledged
                | Cps3Sh7604StartupHandshakePhase::Complete => 0,
            })
        } else {
            None
        }
    }

    pub(crate) fn write_u8(&mut self, address: u32, value: u8) -> bool {
        match (self.phase, address, value) {
            (
                Cps3Sh7604StartupHandshakePhase::Ready,
                CPS3_SH7604_STARTUP_HANDSHAKE_HIGH_ACKNOWLEDGE_ADDRESS,
                CPS3_SH7604_STARTUP_PROBE_READ_VALUE,
            ) => {
                self.phase = Cps3Sh7604StartupHandshakePhase::HighAcknowledged;
                true
            }
            _ => false,
        }
    }

    pub(crate) fn write_u16(&mut self, address: u32, value: u16) -> bool {
        if !matches!(
            self.phase,
            Cps3Sh7604StartupHandshakePhase::HighAcknowledged
                | Cps3Sh7604StartupHandshakePhase::Complete
        ) || address != CPS3_SH7604_STARTUP_HANDSHAKE_LOW_ACKNOWLEDGE_ADDRESS
            || value != 0
        {
            return false;
        }
        self.phase = Cps3Sh7604StartupHandshakePhase::Complete;
        true
    }
}

fn a5_window_contains_span(address: u32, byte_len: u32) -> bool {
    let Some(end_exclusive) = address.checked_add(byte_len) else {
        return false;
    };
    CPS3_SH7604_A5_WINDOW_BASE_ADDRESS <= address
        && end_exclusive <= CPS3_SH7604_A5_WINDOW_END_EXCLUSIVE_ADDRESS
}

/// A physical byte lane in the two-byte WTCNT register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cps3Sh7604WtcntByteLane {
    StatusControl,
    Counter,
}

pub(crate) const fn sh7604_wtcnt_byte_lane(address: u32) -> Option<Cps3Sh7604WtcntByteLane> {
    if address == CPS3_SH7604_WTCNT_ADDRESS {
        Some(Cps3Sh7604WtcntByteLane::StatusControl)
    } else if address == CPS3_SH7604_WTCNT_ADDRESS + 1 {
        Some(Cps3Sh7604WtcntByteLane::Counter)
    } else {
        None
    }
}

pub(crate) const fn sh7604_wtcnt_is_word_address(address: u32) -> bool {
    address == CPS3_SH7604_WTCNT_ADDRESS
}

/// A physical byte lane in the two-byte FMR/SBYCR register pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cps3Sh7604FmrSbycrByteLane {
    FrequencyMultiplier,
    StandbyControl,
}

pub(crate) const fn sh7604_fmr_sbycr_byte_lane(address: u32) -> Option<Cps3Sh7604FmrSbycrByteLane> {
    if address == CPS3_SH7604_FMR_SBYCR_ADDRESS {
        Some(Cps3Sh7604FmrSbycrByteLane::FrequencyMultiplier)
    } else if address == CPS3_SH7604_FMR_SBYCR_ADDRESS + 1 {
        Some(Cps3Sh7604FmrSbycrByteLane::StandbyControl)
    } else {
        None
    }
}

pub(crate) const fn sh7604_fmr_sbycr_is_word_address(address: u32) -> bool {
    address == CPS3_SH7604_FMR_SBYCR_ADDRESS
}

/// Observable state of the bounded SH7604 cache-control register segment.
///
/// `readback_value` has write-only and reserved bits suppressed, matching the byte a CPU can read
/// back. A purge request is recorded, but no cache is present in this research board yet.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3Sh7604CcrState {
    readback_value: u8,
    cache_purge_requests: u64,
}

impl Cps3Sh7604CcrState {
    pub const fn readback_value(self) -> u8 {
        self.readback_value
    }

    pub const fn cache_purge_requests(self) -> u64 {
        self.cache_purge_requests
    }
}

#[derive(Debug, Default, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3Sh7604Ccr {
    readback_value: u8,
    cache_purge_requests: u64,
}

impl Cps3Sh7604Ccr {
    pub(crate) const fn read_u8(&self) -> u8 {
        self.readback_value
    }

    pub(crate) fn write_u8(&mut self, value: u8) {
        self.readback_value = value & CCR_READABLE_CONFIGURATION_MASK;
        if value & CCR_PURGE_REQUEST_BIT != 0 {
            self.cache_purge_requests = self.cache_purge_requests.wrapping_add(1);
        }
    }

    /// A word access at the aligned CCR base reads the byte register zero-extended.
    pub(crate) const fn read_u16(&self) -> u16 {
        self.read_u8() as u16
    }

    /// A word access at the aligned CCR base writes the register's low byte.
    pub(crate) fn write_u16(&mut self, value: u16) {
        self.write_u8(value as u8);
    }

    pub(crate) const fn state(&self) -> Cps3Sh7604CcrState {
        Cps3Sh7604CcrState {
            readback_value: self.readback_value,
            cache_purge_requests: self.cache_purge_requests,
        }
    }
}

/// Observable state of the bounded SH7604 WTCNT register.
///
/// The counter never advances in this research board. Its state changes only through the two
/// documented keyed register writes, so no synthetic timer, reset, or interrupt is introduced.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3Sh7604WtcntState {
    counter: u8,
    control: u8,
}

impl Cps3Sh7604WtcntState {
    pub const fn counter(self) -> u8 {
        self.counter
    }

    pub const fn control(self) -> u8 {
        self.control
    }

    pub const fn readback_word(self) -> u16 {
        u16::from_be_bytes([self.control | WTCNT_STATUS_READBACK_BITS, self.counter])
    }
}

#[derive(Debug, Default, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3Sh7604Wtcnt {
    counter: u8,
    control: u8,
    write_latch: u16,
}

impl Cps3Sh7604Wtcnt {
    pub(crate) const fn read_u8(&self, lane: Cps3Sh7604WtcntByteLane) -> u8 {
        match lane {
            Cps3Sh7604WtcntByteLane::StatusControl => self.control | WTCNT_STATUS_READBACK_BITS,
            Cps3Sh7604WtcntByteLane::Counter => self.counter,
        }
    }

    pub(crate) const fn read_u16(&self) -> u16 {
        self.state().readback_word()
    }

    pub(crate) fn write_u8(&mut self, lane: Cps3Sh7604WtcntByteLane, value: u8) {
        let mut bytes = self.write_latch.to_be_bytes();
        let index = match lane {
            Cps3Sh7604WtcntByteLane::StatusControl => 0,
            Cps3Sh7604WtcntByteLane::Counter => 1,
        };
        bytes[index] = value;
        self.write_latch = u16::from_be_bytes(bytes);
        self.apply_latched_write();
    }

    pub(crate) fn write_u16(&mut self, value: u16) {
        self.write_latch = value;
        self.apply_latched_write();
    }

    pub(crate) const fn state(&self) -> Cps3Sh7604WtcntState {
        Cps3Sh7604WtcntState {
            counter: self.counter,
            control: self.control,
        }
    }

    fn apply_latched_write(&mut self) {
        let [selector, value] = self.write_latch.to_be_bytes();
        match selector {
            WTCNT_COUNTER_WRITE_SELECTOR => {
                self.counter = value;
            }
            WTCNT_CONTROL_WRITE_SELECTOR => {
                self.control =
                    (self.control & value & WTCNT_OVERFLOW_BIT) | (value & !WTCNT_OVERFLOW_BIT);
                if self.control & WTCNT_COUNTER_ENABLE_BIT == 0 {
                    self.counter = 0;
                }
            }
            _ => {}
        }
    }
}

/// Observable state of the bounded SH7604 FMR/SBYCR register pair.
///
/// The high FMR byte is accepted only as a discarded clock-control write. The low SBYCR byte is
/// retained for CPU readback, but does not stop modules in this research board.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3Sh7604FmrSbycrState {
    standby_control: u8,
}

impl Cps3Sh7604FmrSbycrState {
    pub const fn standby_control(self) -> u8 {
        self.standby_control
    }

    pub const fn readback_word(self) -> u16 {
        self.standby_control as u16
    }
}

#[derive(Debug, Default, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3Sh7604FmrSbycr {
    standby_control: u8,
}

impl Cps3Sh7604FmrSbycr {
    pub(crate) const fn read_u8(&self, lane: Cps3Sh7604FmrSbycrByteLane) -> u8 {
        match lane {
            Cps3Sh7604FmrSbycrByteLane::FrequencyMultiplier => 0,
            Cps3Sh7604FmrSbycrByteLane::StandbyControl => self.standby_control,
        }
    }

    pub(crate) const fn read_u16(&self) -> u16 {
        self.state().readback_word()
    }

    pub(crate) fn write_u8(&mut self, lane: Cps3Sh7604FmrSbycrByteLane, value: u8) {
        if let Cps3Sh7604FmrSbycrByteLane::StandbyControl = lane {
            self.standby_control = value;
        }
    }

    /// A full word selects FMR behavior only, so it cannot change SBYCR state.
    pub(crate) const fn write_u16(&mut self, _value: u16) {}

    pub(crate) const fn state(&self) -> Cps3Sh7604FmrSbycrState {
        Cps3Sh7604FmrSbycrState {
            standby_control: self.standby_control,
        }
    }
}
