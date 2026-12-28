//! Bounded SH7604 DMA-controller register state.
//!
//! This module models the CPU-visible register file and its exact big-endian access lanes. The
//! owning CPS-3 bus may execute a bounded transfer plan and report completion back here; this
//! register block does not schedule asynchronous work or raise an interrupt itself.

mod mover;

pub(crate) use mover::{Cps3Sh7604DmacPlanError, Cps3Sh7604DmacTransferPlan};

/// Channel 0 DMA-request control byte-register address.
pub const CPS3_SH7604_DMAC_DRCR0_ADDRESS: u32 = 0xffff_fe71;
/// Channel 1 DMA-request control byte-register address.
pub const CPS3_SH7604_DMAC_DRCR1_ADDRESS: u32 = 0xffff_fe72;
/// Channel 0 source-address register base address.
pub const CPS3_SH7604_DMAC_SAR0_ADDRESS: u32 = 0xffff_ff80;
/// Channel 0 destination-address register base address.
pub const CPS3_SH7604_DMAC_DAR0_ADDRESS: u32 = 0xffff_ff84;
/// Channel 0 transfer-count register base address.
pub const CPS3_SH7604_DMAC_TCR0_ADDRESS: u32 = 0xffff_ff88;
/// Channel 0 channel-control register base address.
pub const CPS3_SH7604_DMAC_CHCR0_ADDRESS: u32 = 0xffff_ff8c;
/// Channel 1 source-address register base address.
pub const CPS3_SH7604_DMAC_SAR1_ADDRESS: u32 = 0xffff_ff90;
/// Channel 1 destination-address register base address.
pub const CPS3_SH7604_DMAC_DAR1_ADDRESS: u32 = 0xffff_ff94;
/// Channel 1 transfer-count register base address.
pub const CPS3_SH7604_DMAC_TCR1_ADDRESS: u32 = 0xffff_ff98;
/// Channel 1 channel-control register base address.
pub const CPS3_SH7604_DMAC_CHCR1_ADDRESS: u32 = 0xffff_ff9c;
/// Channel 0 interrupt-vector register base address.
pub const CPS3_SH7604_DMAC_VCRDMA0_ADDRESS: u32 = 0xffff_ffa0;
/// Channel 1 interrupt-vector register base address.
pub const CPS3_SH7604_DMAC_VCRDMA1_ADDRESS: u32 = 0xffff_ffa8;
/// DMA-operation register base address.
pub const CPS3_SH7604_DMAC_DMAOR_ADDRESS: u32 = 0xffff_ffb0;
/// Each SAR/DAR/TCR/CHCR/VCRDMA/DMAOR register occupies one aligned longword aperture.
///
/// DRCR0 and DRCR1 are the separately declared byte registers above.
pub const CPS3_SH7604_DMAC_REGISTER_WIDTH_BYTES: u32 = 4;
/// Number of independently retained SH7604 DMA channels.
pub const CPS3_SH7604_DMAC_CHANNEL_COUNT: usize = 2;
/// SH7604 external-address mask applied when a DMA request becomes active.
pub const CPS3_SH7604_DMAC_ADDRESS_MASK: u32 = super::CPS3_SH7604_EXTERNAL_ADDRESS_MASK;
/// Hardware transfer count represented by a zero 24-bit TCR value.
pub const CPS3_SH7604_DMAC_ZERO_TCR_TRANSFER_COUNT: u32 = 0x0100_0000;
/// Host-safety ceiling for one synchronously completed DMA request.
pub const CPS3_SH7604_DMAC_MAX_SYNCHRONOUS_TRANSFER_BYTES: u64 = 0x0010_0000;

const TCR_READBACK_MASK: u32 = 0x00ff_ffff;
const VCRDMA_READBACK_MASK: u8 = 0x7f;
const DRCR_READBACK_MASK: u8 = 0x03;
const DMAOR_READBACK_MASK: u8 = 0x0f;
const DMAOR_STICKY_ERROR_BITS: u8 = 0x06;
const DMA_ENABLE_BIT: u32 = 0x01;
const DMA_TRANSFER_END_BIT: u32 = 0x02;

/// CPU-visible state of one bounded SH7604 DMA channel.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    langameos_codec::SchemaWrite,
    langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3Sh7604DmacChannelState {
    request_control: u8,
    source_address: u32,
    destination_address: u32,
    transfer_count: u32,
    channel_control: u32,
}

impl Cps3Sh7604DmacChannelState {
    /// Returns the two-bit DMA-request control register value.
    pub const fn request_control(self) -> u8 {
        self.request_control
    }

    pub const fn source_address(self) -> u32 {
        self.source_address
    }

    pub const fn destination_address(self) -> u32 {
        self.destination_address
    }

    /// Returns the 24-bit transfer-count register value.
    pub const fn transfer_count(self) -> u32 {
        self.transfer_count
    }

    pub const fn channel_control(self) -> u32 {
        self.channel_control
    }
}

/// CPU-visible state of the bounded SH7604 DMA-controller register file.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    langameos_codec::SchemaWrite,
    langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3Sh7604DmacState {
    channels: [Cps3Sh7604DmacChannelState; CPS3_SH7604_DMAC_CHANNEL_COUNT],
    interrupt_vectors: [u8; CPS3_SH7604_DMAC_CHANNEL_COUNT],
    dma_operation: u8,
}

impl Cps3Sh7604DmacState {
    pub const fn channel(self, index: usize) -> Option<Cps3Sh7604DmacChannelState> {
        if index < CPS3_SH7604_DMAC_CHANNEL_COUNT {
            Some(self.channels[index])
        } else {
            None
        }
    }

    pub const fn channel0(self) -> Cps3Sh7604DmacChannelState {
        self.channels[0]
    }

    pub const fn channel1(self) -> Cps3Sh7604DmacChannelState {
        self.channels[1]
    }

    pub const fn interrupt_vector(self, channel: usize) -> Option<u8> {
        if channel < CPS3_SH7604_DMAC_CHANNEL_COUNT {
            Some(self.interrupt_vectors[channel])
        } else {
            None
        }
    }

    pub const fn dma_operation(self) -> u8 {
        self.dma_operation
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cps3Sh7604DmacTransferRequest {
    pub(crate) channel: u8,
    pub(crate) source_address: u32,
    pub(crate) destination_address: u32,
    pub(crate) transfer_count: u32,
    pub(crate) channel_control: u32,
    pub(crate) dma_operation: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DmacRegister {
    SourceAddress(usize),
    DestinationAddress(usize),
    TransferCount(usize),
    ChannelControl(usize),
    InterruptVector(usize),
    DmaOperation,
}

#[derive(Debug, Default, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3Sh7604Dmac {
    state: Cps3Sh7604DmacState,
}

impl Cps3Sh7604Dmac {
    pub(crate) const fn state(&self) -> Cps3Sh7604DmacState {
        self.state
    }

    pub(crate) fn read_u8(&self, address: u32) -> Option<u8> {
        if let Some(channel) = drcr_channel(address) {
            return Some(self.state.channels[channel].request_control & DRCR_READBACK_MASK);
        }
        let (register, lane) = register_and_lane(address)?;
        Some(self.readback(register).to_be_bytes()[lane])
    }

    pub(crate) fn read_u16(&self, address: u32) -> Option<u16> {
        let (register, lane) = transaction_start(address, 2, 1)?;
        let bytes = self.readback(register).to_be_bytes();
        Some(u16::from_be_bytes([bytes[lane], bytes[lane + 1]]))
    }

    pub(crate) fn read_u32(&self, address: u32) -> Option<u32> {
        let (register, lane) = transaction_start(address, 4, 3)?;
        debug_assert_eq!(lane, 0);
        Some(self.readback(register))
    }

    pub(crate) fn write_u8(
        &mut self,
        address: u32,
        value: u8,
    ) -> Result<bool, Cps3Sh7604DmacTransferRequest> {
        if let Some(channel) = drcr_channel(address) {
            self.state.channels[channel].request_control = value & DRCR_READBACK_MASK;
            return Ok(true);
        }
        self.write_transaction(address, &[value], 0)
    }

    pub(crate) fn write_u16(
        &mut self,
        address: u32,
        value: u16,
    ) -> Result<bool, Cps3Sh7604DmacTransferRequest> {
        self.write_transaction(address, &value.to_be_bytes(), 1)
    }

    pub(crate) fn write_u32(
        &mut self,
        address: u32,
        value: u32,
    ) -> Result<bool, Cps3Sh7604DmacTransferRequest> {
        self.write_transaction(address, &value.to_be_bytes(), 3)
    }

    fn write_transaction(
        &mut self,
        address: u32,
        bytes: &[u8],
        alignment_mask: u32,
    ) -> Result<bool, Cps3Sh7604DmacTransferRequest> {
        let Some((register, lane)) = transaction_start(address, bytes.len(), alignment_mask) else {
            return Ok(false);
        };
        match register {
            DmacRegister::SourceAddress(channel) => merge_bytes(
                &mut self.state.channels[channel].source_address,
                lane,
                bytes,
            ),
            DmacRegister::DestinationAddress(channel) => merge_bytes(
                &mut self.state.channels[channel].destination_address,
                lane,
                bytes,
            ),
            DmacRegister::TransferCount(channel) => {
                merge_bytes(
                    &mut self.state.channels[channel].transfer_count,
                    lane,
                    bytes,
                );
                self.state.channels[channel].transfer_count &= TCR_READBACK_MASK;
            }
            DmacRegister::ChannelControl(channel) => {
                let old = self.state.channels[channel].channel_control;
                merge_bytes(
                    &mut self.state.channels[channel].channel_control,
                    lane,
                    bytes,
                );
                if transaction_contains_lane(lane, bytes.len(), 3) {
                    let control = &mut self.state.channels[channel].channel_control;
                    *control = (*control & !DMA_TRANSFER_END_BIT)
                        | (old & *control & DMA_TRANSFER_END_BIT);
                }
            }
            DmacRegister::InterruptVector(channel) => {
                if let Some(value) = transaction_byte_for_lane(lane, bytes, 3) {
                    self.state.interrupt_vectors[channel] = value & VCRDMA_READBACK_MASK;
                }
            }
            DmacRegister::DmaOperation => {
                if let Some(value) = transaction_byte_for_lane(lane, bytes, 3) {
                    let old = self.state.dma_operation;
                    self.state.dma_operation = ((value & !DMAOR_STICKY_ERROR_BITS)
                        | (old & value & DMAOR_STICKY_ERROR_BITS))
                        & DMAOR_READBACK_MASK;
                }
            }
        }

        if matches!(
            register,
            DmacRegister::ChannelControl(_) | DmacRegister::DmaOperation
        ) && let Some(request) = self.next_transfer_request()
        {
            return Err(request);
        }
        Ok(true)
    }

    pub(crate) fn complete_transfer(&mut self, channel: u8) {
        let channel = usize::from(channel);
        debug_assert!(channel < CPS3_SH7604_DMAC_CHANNEL_COUNT);
        if let Some(state) = self.state.channels.get_mut(channel) {
            state.transfer_count = 0;
            state.channel_control |= DMA_TRANSFER_END_BIT;
        }
    }

    const fn readback(&self, register: DmacRegister) -> u32 {
        match register {
            DmacRegister::SourceAddress(channel) => self.state.channels[channel].source_address,
            DmacRegister::DestinationAddress(channel) => {
                self.state.channels[channel].destination_address
            }
            DmacRegister::TransferCount(channel) => {
                self.state.channels[channel].transfer_count & TCR_READBACK_MASK
            }
            DmacRegister::ChannelControl(channel) => self.state.channels[channel].channel_control,
            DmacRegister::InterruptVector(channel) => {
                (self.state.interrupt_vectors[channel] & VCRDMA_READBACK_MASK) as u32
            }
            DmacRegister::DmaOperation => (self.state.dma_operation & DMAOR_READBACK_MASK) as u32,
        }
    }

    pub(crate) fn next_transfer_request(&self) -> Option<Cps3Sh7604DmacTransferRequest> {
        if self.state.dma_operation & DMA_ENABLE_BIT as u8 == 0 {
            return None;
        }
        self.state
            .channels
            .iter()
            .enumerate()
            .find(|(_, channel)| {
                channel.channel_control & DMA_ENABLE_BIT != 0
                    && channel.channel_control & DMA_TRANSFER_END_BIT == 0
            })
            .map(|(channel, state)| Cps3Sh7604DmacTransferRequest {
                channel: channel as u8,
                source_address: state.source_address,
                destination_address: state.destination_address,
                transfer_count: state.transfer_count,
                channel_control: state.channel_control,
                dma_operation: self.state.dma_operation,
            })
    }
}

const fn drcr_channel(address: u32) -> Option<usize> {
    if address == CPS3_SH7604_DMAC_DRCR0_ADDRESS {
        Some(0)
    } else if address == CPS3_SH7604_DMAC_DRCR1_ADDRESS {
        Some(1)
    } else {
        None
    }
}

fn register_and_lane(address: u32) -> Option<(DmacRegister, usize)> {
    const REGISTERS: [(u32, DmacRegister); 11] = [
        (
            CPS3_SH7604_DMAC_SAR0_ADDRESS,
            DmacRegister::SourceAddress(0),
        ),
        (
            CPS3_SH7604_DMAC_DAR0_ADDRESS,
            DmacRegister::DestinationAddress(0),
        ),
        (
            CPS3_SH7604_DMAC_TCR0_ADDRESS,
            DmacRegister::TransferCount(0),
        ),
        (
            CPS3_SH7604_DMAC_CHCR0_ADDRESS,
            DmacRegister::ChannelControl(0),
        ),
        (
            CPS3_SH7604_DMAC_SAR1_ADDRESS,
            DmacRegister::SourceAddress(1),
        ),
        (
            CPS3_SH7604_DMAC_DAR1_ADDRESS,
            DmacRegister::DestinationAddress(1),
        ),
        (
            CPS3_SH7604_DMAC_TCR1_ADDRESS,
            DmacRegister::TransferCount(1),
        ),
        (
            CPS3_SH7604_DMAC_CHCR1_ADDRESS,
            DmacRegister::ChannelControl(1),
        ),
        (
            CPS3_SH7604_DMAC_VCRDMA0_ADDRESS,
            DmacRegister::InterruptVector(0),
        ),
        (
            CPS3_SH7604_DMAC_VCRDMA1_ADDRESS,
            DmacRegister::InterruptVector(1),
        ),
        (CPS3_SH7604_DMAC_DMAOR_ADDRESS, DmacRegister::DmaOperation),
    ];

    REGISTERS.iter().find_map(|(base, register)| {
        address
            .checked_sub(*base)
            .filter(|offset| *offset < CPS3_SH7604_DMAC_REGISTER_WIDTH_BYTES)
            .map(|offset| (*register, offset as usize))
    })
}

fn transaction_start(
    address: u32,
    byte_len: usize,
    alignment_mask: u32,
) -> Option<(DmacRegister, usize)> {
    if address & alignment_mask != 0 {
        return None;
    }
    let (register, lane) = register_and_lane(address)?;
    let last_lane = lane.checked_add(byte_len)?.checked_sub(1)?;
    if last_lane >= CPS3_SH7604_DMAC_REGISTER_WIDTH_BYTES as usize {
        return None;
    }
    let (last_register, _) = register_and_lane(address.checked_add((byte_len - 1) as u32)?)?;
    (register == last_register).then_some((register, lane))
}

fn transaction_contains_lane(start_lane: usize, byte_len: usize, target_lane: usize) -> bool {
    start_lane <= target_lane && target_lane < start_lane + byte_len
}

fn transaction_byte_for_lane(start_lane: usize, bytes: &[u8], target_lane: usize) -> Option<u8> {
    if transaction_contains_lane(start_lane, bytes.len(), target_lane) {
        Some(bytes[target_lane - start_lane])
    } else {
        None
    }
}

fn merge_bytes(register: &mut u32, start_lane: usize, source: &[u8]) {
    let mut bytes = register.to_be_bytes();
    bytes[start_lane..start_lane + source.len()].copy_from_slice(source);
    *register = u32::from_be_bytes(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_registers_preserve_big_endian_lanes_and_tcr_width() {
        let mut dmac = Cps3Sh7604Dmac::default();

        assert_eq!(dmac.read_u32(CPS3_SH7604_DMAC_SAR0_ADDRESS), Some(0));
        assert_eq!(
            dmac.write_u32(CPS3_SH7604_DMAC_SAR0_ADDRESS, 0x1234_5678),
            Ok(true)
        );
        assert_eq!(
            dmac.write_u16(CPS3_SH7604_DMAC_SAR0_ADDRESS, 0xabcd),
            Ok(true)
        );
        assert_eq!(
            dmac.write_u8(CPS3_SH7604_DMAC_SAR0_ADDRESS + 3, 0xef),
            Ok(true)
        );
        assert_eq!(dmac.state().channel0().source_address(), 0xabcd_56ef);

        assert_eq!(
            dmac.write_u32(CPS3_SH7604_DMAC_DAR1_ADDRESS, 0x89ab_cdef),
            Ok(true)
        );
        assert_eq!(dmac.state().channel1().destination_address(), 0x89ab_cdef);

        assert_eq!(
            dmac.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, u32::MAX),
            Ok(true)
        );
        assert_eq!(dmac.state().channel0().transfer_count(), 0x00ff_ffff);
        assert_eq!(dmac.write_u8(CPS3_SH7604_DMAC_TCR0_ADDRESS, 0x12), Ok(true));
        assert_eq!(dmac.state().channel0().transfer_count(), 0x00ff_ffff);
        assert_eq!(dmac.read_u16(CPS3_SH7604_DMAC_TCR0_ADDRESS), Some(0x00ff));
    }

    #[test]
    fn control_vector_and_operation_masks_preserve_status_bits() {
        let mut dmac = Cps3Sh7604Dmac::default();
        dmac.state.channels[0].channel_control = DMA_TRANSFER_END_BIT;

        assert_eq!(
            dmac.write_u32(CPS3_SH7604_DMAC_CHCR0_ADDRESS, u32::MAX),
            Ok(true)
        );
        assert_eq!(dmac.state().channel0().channel_control(), u32::MAX);
        assert_eq!(
            dmac.write_u8(CPS3_SH7604_DMAC_CHCR0_ADDRESS + 3, 0xfd),
            Ok(true)
        );
        assert_eq!(
            dmac.state().channel0().channel_control(),
            !DMA_TRANSFER_END_BIT
        );

        dmac.state.channels[0].channel_control = 0;
        assert_eq!(
            dmac.write_u32(CPS3_SH7604_DMAC_VCRDMA0_ADDRESS, u32::MAX),
            Ok(true)
        );
        assert_eq!(dmac.state().interrupt_vector(0), Some(0x7f));
        assert_eq!(
            dmac.read_u32(CPS3_SH7604_DMAC_VCRDMA0_ADDRESS),
            Some(0x0000_007f)
        );

        dmac.state.dma_operation = DMAOR_STICKY_ERROR_BITS;
        assert_eq!(
            dmac.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0x0f),
            Ok(true)
        );
        assert_eq!(dmac.state().dma_operation(), 0x0f);
        assert_eq!(
            dmac.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0x09),
            Ok(true)
        );
        assert_eq!(dmac.state().dma_operation(), 0x09);
    }

    #[test]
    fn enabling_a_configured_channel_emits_a_request_until_completion() {
        let mut dmac = Cps3Sh7604Dmac::default();
        dmac.write_u32(CPS3_SH7604_DMAC_SAR0_ADDRESS, 0x0600_0000)
            .expect("source state is retained");
        dmac.write_u32(CPS3_SH7604_DMAC_DAR0_ADDRESS, 0x0200_0000)
            .expect("destination state is retained");
        dmac.write_u32(CPS3_SH7604_DMAC_TCR0_ADDRESS, 0x0000_0100)
            .expect("count state is retained");
        assert_eq!(
            dmac.write_u32(CPS3_SH7604_DMAC_CHCR0_ADDRESS, DMA_ENABLE_BIT),
            Ok(true)
        );

        let request = dmac
            .write_u32(CPS3_SH7604_DMAC_DMAOR_ADDRESS, DMA_ENABLE_BIT)
            .expect_err("enabling DMA must not silently discard the requested transfer");
        assert_eq!(request.channel, 0);
        assert_eq!(request.source_address, 0x0600_0000);
        assert_eq!(request.destination_address, 0x0200_0000);
        assert_eq!(request.transfer_count, 0x100);
        assert_eq!(request.channel_control, DMA_ENABLE_BIT);
        assert_eq!(request.dma_operation, DMA_ENABLE_BIT as u8);
        assert_eq!(dmac.state().dma_operation(), DMA_ENABLE_BIT as u8);

        dmac.complete_transfer(request.channel);
        assert_eq!(dmac.state().channel0().transfer_count(), 0);
        assert_eq!(
            dmac.state().channel0().channel_control(),
            DMA_ENABLE_BIT | DMA_TRANSFER_END_BIT
        );
        assert_eq!(dmac.next_transfer_request(), None);

        assert_eq!(
            dmac.write_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 3, 0),
            Ok(true)
        );
    }

    #[test]
    fn gaps_cross_register_transactions_and_unaligned_accesses_remain_unmapped() {
        let mut dmac = Cps3Sh7604Dmac::default();

        assert_eq!(dmac.read_u16(CPS3_SH7604_DMAC_SAR0_ADDRESS + 1), None);
        assert_eq!(dmac.read_u32(CPS3_SH7604_DMAC_SAR0_ADDRESS + 2), None);
        assert_eq!(dmac.read_u8(CPS3_SH7604_DMAC_VCRDMA0_ADDRESS + 4), None);
        assert_eq!(
            dmac.write_u32(CPS3_SH7604_DMAC_VCRDMA0_ADDRESS + 4, 0),
            Ok(false)
        );
        assert_eq!(dmac.read_u8(CPS3_SH7604_DMAC_VCRDMA1_ADDRESS - 1), None);
        assert_eq!(dmac.read_u8(CPS3_SH7604_DMAC_DMAOR_ADDRESS + 4), None);
    }

    #[test]
    fn request_control_registers_are_independent_masked_byte_devices() {
        let mut dmac = Cps3Sh7604Dmac::default();

        assert_eq!(
            dmac.write_u8(CPS3_SH7604_DMAC_DRCR0_ADDRESS, 0xff),
            Ok(true)
        );
        assert_eq!(
            dmac.write_u8(CPS3_SH7604_DMAC_DRCR1_ADDRESS, 0x02),
            Ok(true)
        );
        assert_eq!(dmac.read_u8(CPS3_SH7604_DMAC_DRCR0_ADDRESS), Some(0x03));
        assert_eq!(dmac.read_u8(CPS3_SH7604_DMAC_DRCR1_ADDRESS), Some(0x02));
        assert_eq!(dmac.state().channel0().request_control(), 0x03);
        assert_eq!(dmac.state().channel1().request_control(), 0x02);

        assert_eq!(dmac.read_u8(CPS3_SH7604_DMAC_DRCR0_ADDRESS - 1), None);
        assert_eq!(dmac.read_u8(CPS3_SH7604_DMAC_DRCR1_ADDRESS + 1), None);
        assert_eq!(dmac.read_u16(CPS3_SH7604_DMAC_DRCR1_ADDRESS), None);
        assert_eq!(
            dmac.write_u16(CPS3_SH7604_DMAC_DRCR1_ADDRESS, u16::MAX),
            Ok(false)
        );
    }
}
