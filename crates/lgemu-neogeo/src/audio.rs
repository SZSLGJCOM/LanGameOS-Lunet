//! YM2610 raw ADPCM sample-address and write-observation helpers.
//!
//! This module owns the two immutable byte address spaces fed to the
//! YM2610 implementation and the bounded Z80 address/data write transaction
//! boundary. The separate `ym2610` module decodes samples and synthesizes
//! FM/SSG; `audio_cpu` supplies its bound media and execution clock.

use std::fmt;

pub const MVS_YM2610_SAMPLE_ADDRESS_BITS: u8 = 24;
pub const MVS_YM2610_MAX_SAMPLE_ADDRESS: u32 = 0x00ff_ffff;
const MVS_YM2610_PORT_ADDRESS: u8 = 0x04;
const MVS_YM2610_PORT_DATA: u8 = 0x05;
const MVS_YM2610_PORT_UPPER_ADDRESS: u8 = 0x06;
const MVS_YM2610_PORT_UPPER_DATA: u8 = 0x07;

/// One low-byte address decoded by the MVS Z80 YM2610 I/O window.
///
/// The `ym2610` core implements register effects. This enum preserves
/// which side of the address/data boundary a
/// Z80 output targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NeoGeoMvsYm2610Port {
    Address,
    Data,
    UpperAddress,
    UpperData,
}

impl NeoGeoMvsYm2610Port {
    pub(crate) const fn from_z80_port(port: u16) -> Option<Self> {
        match port as u8 {
            MVS_YM2610_PORT_ADDRESS => Some(Self::Address),
            MVS_YM2610_PORT_DATA => Some(Self::Data),
            MVS_YM2610_PORT_UPPER_ADDRESS => Some(Self::UpperAddress),
            MVS_YM2610_PORT_UPPER_DATA => Some(Self::UpperData),
            _ => None,
        }
    }
}

/// The latest accepted YM2610 address/data transaction.
///
/// This is observability for the audio-CPU foundation, not a mirror of a
/// mutable YM2610 register file and not evidence of a sound effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NeoGeoMvsYm2610DataWrite {
    pub register: u16,
    pub value: u8,
}

/// Immutable state exposed by the bounded YM2610 write-port model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct NeoGeoMvsYm2610PortSnapshot {
    pub selected_register: u16,
    pub last_data_write: Option<NeoGeoMvsYm2610DataWrite>,
}

/// Z80-visible YM2610 address/data transaction state.
///
/// It deliberately retains no synthesized signal, timer state, status bits,
/// or semantic register file. A data write sent through the other address
/// page is discarded, matching the port-pair routing without asserting a
/// register-level result.
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct NeoGeoMvsYm2610PortState {
    snapshot: NeoGeoMvsYm2610PortSnapshot,
}

impl NeoGeoMvsYm2610PortState {
    pub(crate) fn write(&mut self, port: NeoGeoMvsYm2610Port, value: u8) {
        match port {
            NeoGeoMvsYm2610Port::Address => {
                self.snapshot.selected_register = u16::from(value);
            }
            NeoGeoMvsYm2610Port::Data if self.snapshot.selected_register & 0x0100 == 0 => {
                self.record_data_write(value);
            }
            NeoGeoMvsYm2610Port::UpperAddress => {
                self.snapshot.selected_register = 0x0100 | u16::from(value);
            }
            NeoGeoMvsYm2610Port::UpperData if self.snapshot.selected_register & 0x0100 != 0 => {
                self.record_data_write(value);
            }
            NeoGeoMvsYm2610Port::Data | NeoGeoMvsYm2610Port::UpperData => {}
        }
    }

    pub(crate) fn snapshot(&self) -> NeoGeoMvsYm2610PortSnapshot {
        self.snapshot
    }

    fn record_data_write(&mut self, value: u8) {
        self.snapshot.last_data_write = Some(NeoGeoMvsYm2610DataWrite {
            register: self.snapshot.selected_register,
            value,
        });
    }
}

/// Failure while reading a raw MVS YM2610 sample-address space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeoGeoMvsYm2610SampleBusError {
    MissingAdpcmA,
    AddressOutsideSampleBus { address: u32 },
    AdpcmAOutOfBounds { address: u32, available: usize },
    AdpcmBOutOfBounds { address: u32, available: usize },
}

impl fmt::Display for NeoGeoMvsYm2610SampleBusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingAdpcmA => {
                formatter.write_str("MVS YM2610 sample bus requires a non-empty ADPCM-A image")
            }
            Self::AddressOutsideSampleBus { address } => write!(
                formatter,
                "MVS YM2610 sample address {address:#010x} exceeds its 24-bit bus"
            ),
            Self::AdpcmAOutOfBounds { address, available } => write!(
                formatter,
                "MVS YM2610 ADPCM-A address {address:#08x} is outside its {available:#x}-byte image"
            ),
            Self::AdpcmBOutOfBounds { address, available } => write!(
                formatter,
                "MVS YM2610 ADPCM-B address {address:#08x} is outside its {available:#x}-byte image"
            ),
        }
    }
}

impl std::error::Error for NeoGeoMvsYm2610SampleBusError {}

/// Immutable raw ADPCM address spaces for a future YM2610 device boundary.
///
/// The constructor is test-only: MVS media has no admitted audio-execution
/// route yet. When no ADPCM-B image is supplied, the B address space aliases
/// ADPCM-A, matching the specifically attributed device-address behavior.
pub struct NeoGeoMvsYm2610SampleBus {
    adpcm_a: Box<[u8]>,
    adpcm_b: Option<Box<[u8]>>,
}

impl fmt::Debug for NeoGeoMvsYm2610SampleBus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NeoGeoMvsYm2610SampleBus")
            .field("adpcm_a_bytes", &self.adpcm_a.len())
            .field(
                "adpcm_b_bytes",
                &self.adpcm_b.as_ref().map(|bytes| bytes.len()),
            )
            .finish()
    }
}

impl NeoGeoMvsYm2610SampleBus {
    #[cfg(test)]
    fn synthetic(
        adpcm_a: Vec<u8>,
        adpcm_b: Option<Vec<u8>>,
    ) -> Result<Self, NeoGeoMvsYm2610SampleBusError> {
        if adpcm_a.is_empty() {
            return Err(NeoGeoMvsYm2610SampleBusError::MissingAdpcmA);
        }
        Ok(Self {
            adpcm_a: adpcm_a.into_boxed_slice(),
            adpcm_b: adpcm_b.map(Vec::into_boxed_slice),
        })
    }

    /// Reads the raw ADPCM-A byte selected by a future YM2610 core.
    pub fn read_adpcm_a(&self, address: u32) -> Result<u8, NeoGeoMvsYm2610SampleBusError> {
        ensure_sample_address(address)?;
        self.adpcm_a.get(address as usize).copied().ok_or(
            NeoGeoMvsYm2610SampleBusError::AdpcmAOutOfBounds {
                address,
                available: self.adpcm_a.len(),
            },
        )
    }

    /// Reads the raw ADPCM-B byte, or ADPCM-A when no B image is installed.
    pub fn read_adpcm_b(&self, address: u32) -> Result<u8, NeoGeoMvsYm2610SampleBusError> {
        ensure_sample_address(address)?;
        let Some(adpcm_b) = self.adpcm_b.as_deref() else {
            return self.read_adpcm_a(address);
        };
        adpcm_b.get(address as usize).copied().ok_or(
            NeoGeoMvsYm2610SampleBusError::AdpcmBOutOfBounds {
                address,
                available: adpcm_b.len(),
            },
        )
    }
}

fn ensure_sample_address(address: u32) -> Result<(), NeoGeoMvsYm2610SampleBusError> {
    if address <= MVS_YM2610_MAX_SAMPLE_ADDRESS {
        Ok(())
    } else {
        Err(NeoGeoMvsYm2610SampleBusError::AddressOutsideSampleBus { address })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        NeoGeoMvsYm2610DataWrite, NeoGeoMvsYm2610Port, NeoGeoMvsYm2610PortState,
        NeoGeoMvsYm2610SampleBus,
    };

    #[test]
    fn address_and_data_ports_retain_only_matching_page_transactions() {
        let mut ports = NeoGeoMvsYm2610PortState::default();

        assert_eq!(ports.snapshot().selected_register, 0);
        ports.write(NeoGeoMvsYm2610Port::Address, 0x2d);
        ports.write(NeoGeoMvsYm2610Port::Data, 0xaa);
        assert_eq!(
            ports.snapshot().last_data_write,
            Some(NeoGeoMvsYm2610DataWrite {
                register: 0x002d,
                value: 0xaa,
            })
        );

        ports.write(NeoGeoMvsYm2610Port::UpperData, 0x55);
        assert_eq!(
            ports.snapshot().last_data_write,
            Some(NeoGeoMvsYm2610DataWrite {
                register: 0x002d,
                value: 0xaa,
            })
        );

        ports.write(NeoGeoMvsYm2610Port::UpperAddress, 0x3a);
        ports.write(NeoGeoMvsYm2610Port::Data, 0x11);
        ports.write(NeoGeoMvsYm2610Port::UpperData, 0x66);
        assert_eq!(ports.snapshot().selected_register, 0x013a);
        assert_eq!(
            ports.snapshot().last_data_write,
            Some(NeoGeoMvsYm2610DataWrite {
                register: 0x013a,
                value: 0x66,
            })
        );
    }

    #[test]
    fn ym2610_window_decodes_only_the_z80_port_low_byte() {
        assert_eq!(
            NeoGeoMvsYm2610Port::from_z80_port(0xa504),
            Some(NeoGeoMvsYm2610Port::Address)
        );
        assert_eq!(
            NeoGeoMvsYm2610Port::from_z80_port(0x7f07),
            Some(NeoGeoMvsYm2610Port::UpperData)
        );
        assert_eq!(NeoGeoMvsYm2610Port::from_z80_port(0x0008), None);
    }

    #[test]
    fn absent_adpcm_b_aliases_adpcm_a_without_synthesis() {
        let bus = NeoGeoMvsYm2610SampleBus::synthetic(vec![0x12, 0x34], None).unwrap();

        assert_eq!(bus.read_adpcm_a(1).unwrap(), 0x34);
        assert_eq!(bus.read_adpcm_b(1).unwrap(), 0x34);
    }

    #[test]
    fn explicit_adpcm_b_is_separate_and_out_of_range_addresses_fail() {
        let bus = NeoGeoMvsYm2610SampleBus::synthetic(vec![0x12], Some(vec![0x56])).unwrap();

        assert_eq!(bus.read_adpcm_b(0).unwrap(), 0x56);
        assert!(
            bus.read_adpcm_b(1)
                .unwrap_err()
                .to_string()
                .contains("outside")
        );
        assert!(
            bus.read_adpcm_a(0x0100_0000)
                .unwrap_err()
                .to_string()
                .contains("24-bit")
        );
    }
}
