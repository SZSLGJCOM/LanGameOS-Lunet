use super::{
    CPS3_SH7604_DMAC_ADDRESS_MASK, CPS3_SH7604_DMAC_MAX_SYNCHRONOUS_TRANSFER_BYTES,
    CPS3_SH7604_DMAC_ZERO_TCR_TRANSFER_COUNT, Cps3Sh7604DmacTransferRequest,
};

const SOURCE_ADDRESS_MODE_SHIFT: u32 = 12;
const DESTINATION_ADDRESS_MODE_SHIFT: u32 = 14;
const TRANSFER_SIZE_SHIFT: u32 = 10;
const FIELD_MASK: u32 = 0x03;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cps3Sh7604DmacPlanError {
    InvalidSourceAddressMode {
        mode: u8,
    },
    InvalidDestinationAddressMode {
        mode: u8,
    },
    TransferExceedsSynchronousLimit {
        requested_byte_len: u64,
        max_byte_len: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddressMode {
    Fixed,
    Increment,
    Decrement,
}

impl AddressMode {
    fn decode_source(value: u8) -> Result<Self, Cps3Sh7604DmacPlanError> {
        Self::decode(value).ok_or(Cps3Sh7604DmacPlanError::InvalidSourceAddressMode { mode: value })
    }

    fn decode_destination(value: u8) -> Result<Self, Cps3Sh7604DmacPlanError> {
        Self::decode(value)
            .ok_or(Cps3Sh7604DmacPlanError::InvalidDestinationAddressMode { mode: value })
    }

    const fn decode(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Fixed),
            1 => Some(Self::Increment),
            2 => Some(Self::Decrement),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AddressCursor {
    address: u32,
    mode: AddressMode,
    step: u32,
}

impl AddressCursor {
    fn next(&mut self) -> u32 {
        match self.mode {
            AddressMode::Fixed => self.address,
            AddressMode::Increment => {
                let current = self.address;
                self.address = self.address.wrapping_add(self.step);
                current
            }
            AddressMode::Decrement => {
                self.address = self.address.wrapping_sub(self.step);
                self.address
            }
        }
    }
}

/// Decoded, bounded address sequence for one active SH7604 DMA request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cps3Sh7604DmacTransferPlan {
    source_address: u32,
    destination_address: u32,
    source_mode: AddressMode,
    destination_mode: AddressMode,
    group_count: u32,
    group_byte_len: u8,
    requested_byte_len: u64,
}

impl Cps3Sh7604DmacTransferPlan {
    pub(crate) fn new(
        request: Cps3Sh7604DmacTransferRequest,
    ) -> Result<Self, Cps3Sh7604DmacPlanError> {
        let source_mode_value =
            ((request.channel_control >> SOURCE_ADDRESS_MODE_SHIFT) & FIELD_MASK) as u8;
        let destination_mode_value =
            ((request.channel_control >> DESTINATION_ADDRESS_MODE_SHIFT) & FIELD_MASK) as u8;
        let source_mode = AddressMode::decode_source(source_mode_value)?;
        let destination_mode = AddressMode::decode_destination(destination_mode_value)?;
        let transfer_size = ((request.channel_control >> TRANSFER_SIZE_SHIFT) & FIELD_MASK) as u8;

        let transfer_count = if request.transfer_count == 0 {
            CPS3_SH7604_DMAC_ZERO_TCR_TRANSFER_COUNT
        } else {
            request.transfer_count
        };
        let (group_count, group_byte_len, source_mode): (u32, u8, AddressMode) = match transfer_size
        {
            0 => (transfer_count, 1, source_mode),
            1 => (transfer_count, 2, source_mode),
            2 => (transfer_count, 4, source_mode),
            3 => (transfer_count & !3, 4, AddressMode::Increment),
            _ => unreachable!("the transfer-size field is two bits"),
        };
        let group_count = if transfer_size == 3 {
            group_count / 4
        } else {
            group_count
        };
        let group_byte_len = if transfer_size == 3 {
            16
        } else {
            group_byte_len
        };
        let requested_byte_len = u64::from(group_count) * u64::from(group_byte_len);
        if requested_byte_len > CPS3_SH7604_DMAC_MAX_SYNCHRONOUS_TRANSFER_BYTES {
            return Err(Cps3Sh7604DmacPlanError::TransferExceedsSynchronousLimit {
                requested_byte_len,
                max_byte_len: CPS3_SH7604_DMAC_MAX_SYNCHRONOUS_TRANSFER_BYTES,
            });
        }

        let alignment_mask = match transfer_size {
            0 => 0,
            1 => 1,
            2 | 3 => 3,
            _ => unreachable!("the transfer-size field is two bits"),
        };
        Ok(Self {
            source_address: (request.source_address & CPS3_SH7604_DMAC_ADDRESS_MASK)
                & !alignment_mask,
            destination_address: (request.destination_address & CPS3_SH7604_DMAC_ADDRESS_MASK)
                & !alignment_mask,
            source_mode,
            destination_mode,
            group_count,
            group_byte_len,
            requested_byte_len,
        })
    }

    #[cfg(test)]
    const fn requested_byte_len(self) -> u64 {
        self.requested_byte_len
    }

    pub(crate) fn try_for_each_group<E>(
        self,
        mut visit: impl FnMut(u32, u32, usize) -> Result<(), E>,
    ) -> Result<(), E> {
        let step = u32::from(self.group_byte_len);
        let mut source = AddressCursor {
            address: self.source_address,
            mode: self.source_mode,
            step,
        };
        let mut destination = AddressCursor {
            address: self.destination_address,
            mode: self.destination_mode,
            step,
        };
        for _ in 0..self.group_count {
            visit(
                source.next(),
                destination.next(),
                usize::from(self.group_byte_len),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(
        source_address: u32,
        destination_address: u32,
        transfer_count: u32,
        channel_control: u32,
    ) -> Cps3Sh7604DmacTransferRequest {
        Cps3Sh7604DmacTransferRequest {
            channel: 0,
            source_address,
            destination_address,
            transfer_count,
            channel_control,
            dma_operation: 1,
        }
    }

    #[test]
    fn longword_plan_masks_aligns_and_increments_both_addresses() {
        let plan = Cps3Sh7604DmacTransferPlan::new(request(
            0x2001_ff02,
            0x27ff_0003,
            3,
            (1 << SOURCE_ADDRESS_MODE_SHIFT)
                | (1 << DESTINATION_ADDRESS_MODE_SHIFT)
                | (2 << TRANSFER_SIZE_SHIFT),
        ))
        .expect("three longwords fit the synchronous bound");
        let mut groups = Vec::new();
        plan.try_for_each_group::<()>(|source, destination, byte_len| {
            groups.push((source, destination, byte_len));
            Ok(())
        })
        .unwrap();

        assert_eq!(plan.requested_byte_len(), 12);
        assert_eq!(
            groups,
            vec![
                (0x0001_ff00, 0x07ff_0000, 4),
                (0x0001_ff04, 0x07ff_0004, 4),
                (0x0001_ff08, 0x07ff_0008, 4),
            ]
        );
    }

    #[test]
    fn decrement_mode_predecrements_each_word_and_fixed_mode_does_not_advance() {
        let plan = Cps3Sh7604DmacTransferPlan::new(request(
            0x0200_0010,
            0x0200_0040,
            2,
            (2 << SOURCE_ADDRESS_MODE_SHIFT) | (1 << TRANSFER_SIZE_SHIFT),
        ))
        .unwrap();
        let mut groups = Vec::new();
        plan.try_for_each_group::<()>(|source, destination, byte_len| {
            groups.push((source, destination, byte_len));
            Ok(())
        })
        .unwrap();
        assert_eq!(
            groups,
            vec![(0x0200_000e, 0x0200_0040, 2), (0x0200_000c, 0x0200_0040, 2),]
        );
    }

    #[test]
    fn burst_rounds_count_down_to_four_units_and_uses_sixteen_byte_groups() {
        let plan = Cps3Sh7604DmacTransferPlan::new(request(
            0x0200_0003,
            0x0200_004f,
            5,
            (2 << DESTINATION_ADDRESS_MODE_SHIFT) | (3 << TRANSFER_SIZE_SHIFT),
        ))
        .unwrap();
        let mut groups = Vec::new();
        plan.try_for_each_group::<()>(|source, destination, byte_len| {
            groups.push((source, destination, byte_len));
            Ok(())
        })
        .unwrap();
        assert_eq!(groups, vec![(0x0200_0000, 0x0200_003c, 16)]);
    }

    #[test]
    fn zero_tcr_expansion_and_reserved_address_modes_fail_explicitly() {
        assert_eq!(
            Cps3Sh7604DmacTransferPlan::new(request(0, 0, 0, 0)),
            Err(Cps3Sh7604DmacPlanError::TransferExceedsSynchronousLimit {
                requested_byte_len: u64::from(CPS3_SH7604_DMAC_ZERO_TCR_TRANSFER_COUNT),
                max_byte_len: CPS3_SH7604_DMAC_MAX_SYNCHRONOUS_TRANSFER_BYTES,
            })
        );
        assert_eq!(
            Cps3Sh7604DmacTransferPlan::new(request(0, 0, 1, 3 << SOURCE_ADDRESS_MODE_SHIFT)),
            Err(Cps3Sh7604DmacPlanError::InvalidSourceAddressMode { mode: 3 })
        );
        assert_eq!(
            Cps3Sh7604DmacTransferPlan::new(request(0, 0, 1, 3 << DESTINATION_ADDRESS_MODE_SHIFT)),
            Err(Cps3Sh7604DmacPlanError::InvalidDestinationAddressMode { mode: 3 })
        );
    }
}
