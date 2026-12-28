//! Trace-only boundary for the CPS-3 WD33C93 indirect port.
//!
//! This module deliberately records a selected port access and asks execution to stop. It does
//! not emulate a WD33C93, a SCSI bus, a CD-ROM target, or any no-media response. Those outcomes
//! choose materially different BIOS branches and require a caller-supplied trace before they can
//! be modeled honestly.

use crate::program_views::Cps3BusAccessWidth;

/// Base of the CPS-3 WD33C93 indirect-controller aperture.
pub const CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS: u32 = 0x0514_0000;
/// Exclusive end of the CPS-3 WD33C93 indirect-controller aperture.
pub const CPS3_SCSI_WD33C93_INDIRECT_END_EXCLUSIVE_ADDRESS: u32 =
    CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS + 4;

const INDIRECT_ADDRESS_OR_AUXILIARY_STATUS_LANE: u8 = 1 << 1;
const SELECTED_REGISTER_LANE: u8 = 1 << 3;

/// Direction of a trace-only WD33C93 aperture transaction.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub enum Cps3ScsiTraceDirection {
    Read,
    Write,
}

/// One byte lane selected by the CPS-3 WD33C93 indirect-controller aperture.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub enum Cps3ScsiTracePort {
    /// Write the controller's indirect register address, or read its auxiliary status.
    IndirectAddressOrAuxiliaryStatus,
    /// Read or write the register currently selected through the other port.
    SelectedRegister,
}

/// A bounded record of one selected CPS-3 WD33C93 aperture access.
///
/// `requested_address` preserves the CPU-visible address, while `normalized_address` preserves
/// the physical CPS-3 address after the SH7604 external-address alias. For writes, each selected
/// lane carries the byte that would have reached that port; reads deliberately expose no value
/// because this trace boundary never fabricates a controller response.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3ScsiTraceAccess {
    requested_address: u32,
    normalized_address: u32,
    width: Cps3BusAccessWidth,
    direction: Cps3ScsiTraceDirection,
    selected_lanes: u8,
    indirect_address_or_auxiliary_status_write_value: Option<u8>,
    selected_register_write_value: Option<u8>,
}

impl Cps3ScsiTraceAccess {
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

    pub const fn direction(self) -> Cps3ScsiTraceDirection {
        self.direction
    }

    /// Whether this transaction selected the given physical WD33C93 byte lane.
    pub const fn selects_port(self, port: Cps3ScsiTracePort) -> bool {
        self.selected_lanes & lane_for_port(port) != 0
    }

    /// Write byte for a selected port, or `None` for reads and unselected ports.
    pub const fn write_value(self, port: Cps3ScsiTracePort) -> Option<u8> {
        match port {
            Cps3ScsiTracePort::IndirectAddressOrAuxiliaryStatus => {
                self.indirect_address_or_auxiliary_status_write_value
            }
            Cps3ScsiTracePort::SelectedRegister => self.selected_register_write_value,
        }
    }

    pub(crate) fn read(
        requested_address: u32,
        normalized_address: u32,
        width: Cps3BusAccessWidth,
    ) -> Option<Self> {
        let selected_lanes = selected_lanes(normalized_address, width)?;
        Some(Self {
            requested_address,
            normalized_address,
            width,
            direction: Cps3ScsiTraceDirection::Read,
            selected_lanes,
            indirect_address_or_auxiliary_status_write_value: None,
            selected_register_write_value: None,
        })
    }

    pub(crate) fn write(
        requested_address: u32,
        normalized_address: u32,
        width: Cps3BusAccessWidth,
        bytes: &[u8],
    ) -> Option<Self> {
        let selected_lanes = selected_lanes(normalized_address, width)?;
        debug_assert_eq!(bytes.len(), width_byte_len(width));

        Some(Self {
            requested_address,
            normalized_address,
            width,
            direction: Cps3ScsiTraceDirection::Write,
            selected_lanes,
            indirect_address_or_auxiliary_status_write_value: selected_write_value(
                normalized_address,
                bytes,
                INDIRECT_ADDRESS_OR_AUXILIARY_STATUS_LANE,
            ),
            selected_register_write_value: selected_write_value(
                normalized_address,
                bytes,
                SELECTED_REGISTER_LANE,
            ),
        })
    }
}

/// Fixed-size diagnostics for accesses that reached selected WD33C93 byte lanes.
///
/// The first record remains available for reproducible BIOS investigation; the latest record and
/// saturating counters help callers inspect direct bus probes. Every recorded access still fails,
/// so normal board execution cannot proceed past an unmodeled SCSI response.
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
pub struct Cps3ScsiTraceState {
    read_count: u32,
    write_count: u32,
    first_access: Option<Cps3ScsiTraceAccess>,
    last_access: Option<Cps3ScsiTraceAccess>,
}

impl Cps3ScsiTraceState {
    pub const fn read_count(self) -> u32 {
        self.read_count
    }

    pub const fn write_count(self) -> u32 {
        self.write_count
    }

    pub const fn first_access(self) -> Option<Cps3ScsiTraceAccess> {
        self.first_access
    }

    pub const fn last_access(self) -> Option<Cps3ScsiTraceAccess> {
        self.last_access
    }

    pub(crate) fn record(&mut self, access: Cps3ScsiTraceAccess) {
        match access.direction() {
            Cps3ScsiTraceDirection::Read => {
                self.read_count = self.read_count.saturating_add(1);
            }
            Cps3ScsiTraceDirection::Write => {
                self.write_count = self.write_count.saturating_add(1);
            }
        }
        if self.first_access.is_none() {
            self.first_access = Some(access);
        }
        self.last_access = Some(access);
    }
}

const fn lane_for_port(port: Cps3ScsiTracePort) -> u8 {
    match port {
        Cps3ScsiTracePort::IndirectAddressOrAuxiliaryStatus => {
            INDIRECT_ADDRESS_OR_AUXILIARY_STATUS_LANE
        }
        Cps3ScsiTracePort::SelectedRegister => SELECTED_REGISTER_LANE,
    }
}

fn selected_lanes(address: u32, width: Cps3BusAccessWidth) -> Option<u8> {
    let byte_len = width_byte_len(width);
    let end_exclusive_address = address.checked_add(byte_len as u32)?;
    if address < CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS
        || end_exclusive_address > CPS3_SCSI_WD33C93_INDIRECT_END_EXCLUSIVE_ADDRESS
    {
        return None;
    }

    let mut lanes = 0;
    for byte_offset in 0..byte_len {
        let lane = 1_u8 << (address - CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS + byte_offset as u32);
        lanes |= lane
    }
    let selected_lanes =
        lanes & (INDIRECT_ADDRESS_OR_AUXILIARY_STATUS_LANE | SELECTED_REGISTER_LANE);
    (selected_lanes != 0).then_some(selected_lanes)
}

fn selected_write_value(address: u32, bytes: &[u8], selected_lane: u8) -> Option<u8> {
    let selected_offset = selected_lane.trailing_zeros();
    let byte_index = selected_offset
        .checked_sub(address.checked_sub(CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS)?)?;
    bytes.get(byte_index as usize).copied()
}

const fn width_byte_len(width: Cps3BusAccessWidth) -> usize {
    match width {
        Cps3BusAccessWidth::Byte => 1,
        Cps3BusAccessWidth::Word => 2,
        Cps3BusAccessWidth::Long => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS, Cps3ScsiTraceAccess, Cps3ScsiTraceDirection,
        Cps3ScsiTracePort, Cps3ScsiTraceState,
    };
    use crate::program_views::Cps3BusAccessWidth;

    #[test]
    fn longword_trace_keeps_the_two_selected_port_bytes_in_physical_order() {
        let access = Cps3ScsiTraceAccess::write(
            CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS,
            CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS,
            Cps3BusAccessWidth::Long,
            &[0x00, 0xaa, 0x00, 0xdd],
        )
        .expect("the full four-byte aperture contains both selected lanes");

        assert_eq!(access.direction(), Cps3ScsiTraceDirection::Write);
        assert!(access.selects_port(Cps3ScsiTracePort::IndirectAddressOrAuxiliaryStatus));
        assert!(access.selects_port(Cps3ScsiTracePort::SelectedRegister));
        assert_eq!(
            access.write_value(Cps3ScsiTracePort::IndirectAddressOrAuxiliaryStatus),
            Some(0xaa)
        );
        assert_eq!(
            access.write_value(Cps3ScsiTracePort::SelectedRegister),
            Some(0xdd)
        );
    }

    #[test]
    fn unselected_lanes_do_not_create_trace_records() {
        assert!(
            Cps3ScsiTraceAccess::read(
                CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS,
                CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS,
                Cps3BusAccessWidth::Byte,
            )
            .is_none()
        );
        assert!(
            Cps3ScsiTraceAccess::read(
                CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS + 2,
                CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS + 2,
                Cps3BusAccessWidth::Byte,
            )
            .is_none()
        );
    }

    #[test]
    fn state_retains_first_and_latest_records_with_saturating_counters() {
        let first = Cps3ScsiTraceAccess::read(
            CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS + 1,
            CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS + 1,
            Cps3BusAccessWidth::Byte,
        )
        .expect("selected address lane is traceable");
        let last = Cps3ScsiTraceAccess::write(
            CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS + 3,
            CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS + 3,
            Cps3BusAccessWidth::Byte,
            &[0x42],
        )
        .expect("selected register lane is traceable");
        let mut state = Cps3ScsiTraceState {
            read_count: u32::MAX,
            ..Cps3ScsiTraceState::default()
        };

        state.record(first);
        state.record(last);

        assert_eq!(state.read_count(), u32::MAX);
        assert_eq!(state.write_count(), 1);
        assert_eq!(state.first_access(), Some(first));
        assert_eq!(state.last_access(), Some(last));
    }
}
