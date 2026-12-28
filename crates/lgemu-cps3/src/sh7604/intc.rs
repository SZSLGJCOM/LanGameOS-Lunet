//! Bounded SH7604 interrupt-control state used by the CPS-3 main CPU.
//!
//! This models ICR's byte/word configuration lanes, external-IRL arbitration, and the publicly
//! documented IPRB / VCRA-VCRD retain-and-readback window at 0xfffffe60. It does not model NMI
//! input level, SCI/FRT peripheral timers, on-chip priority arbitration beyond retained IPRB
//! bits, or VECMD external-vector data.

use lgemu_sh2::Sh2MaskableInterrupt;

use crate::{Cps3IrqAckLine, Cps3IrqState};

/// SH7604 interrupt-control register address.
pub const CPS3_SH7604_INTC_ICR_ADDRESS: u32 = 0xffff_fee0;
/// ICR occupies one aligned word in this bounded model. A longword beginning here is rejected
/// atomically because its remaining lanes would enter unmodeled IPRA; this prevents the SH-2
/// generic byte fallback from partially changing ICR state. It is not a claim that all SH7604
/// longword bus behavior is invalid.
pub const CPS3_SH7604_INTC_ICR_WIDTH_BYTES: u32 = 2;

/// SH7604 IPRB base address (SCI/FRT interrupt priority nibbles).
pub const CPS3_SH7604_INTC_IPRB_ADDRESS: u32 = 0xffff_fe60;
/// SH7604 VCRA base address (SCI receive-error / receive-data vectors).
pub const CPS3_SH7604_INTC_VCRA_ADDRESS: u32 = 0xffff_fe62;
/// SH7604 VCRB base address (SCI transmit-data / transmit-end vectors).
pub const CPS3_SH7604_INTC_VCRB_ADDRESS: u32 = 0xffff_fe64;
/// SH7604 VCRC base address (FRT input-capture / output-compare vectors).
pub const CPS3_SH7604_INTC_VCRC_ADDRESS: u32 = 0xffff_fe66;
/// SH7604 VCRD base address (FRT overflow vector in the high byte).
pub const CPS3_SH7604_INTC_VCRD_ADDRESS: u32 = 0xffff_fe68;
/// First address after the bounded IPRB/VCRA-VCRD window.
pub const CPS3_SH7604_INTC_IPRB_VCR_END_EXCLUSIVE_ADDRESS: u32 = 0xffff_fe6a;

const ICR_NMIE_BIT: u16 = 0x0100;
const ICR_VECMD_BIT: u16 = 0x0001;
const ICR_CONFIGURATION_MASK: u16 = ICR_NMIE_BIT | ICR_VECMD_BIT;
/// Hitachi SH7604 IPRB retains only the two high-byte priority nibbles.
const IPRB_READBACK_MASK: u16 = 0xff00;
/// Hitachi SH7604 VCRA/VCRB/VCRC retain seven vector bits in each byte.
const VCR_READBACK_MASK: u16 = 0x7f7f;
/// VCRD retains only the high-byte overflow vector; the low byte is unused.
const VCRD_READBACK_MASK: u16 = 0x7f00;

/// CPU-visible configuration state for the bounded SH7604 ICR / IPRB / VCR window.
///
/// Bit 15's live NMI input indication is intentionally absent because this research board has no
/// external NMI source. Retained IPRB/VCR values are bus-visible only: this board does not yet
/// deliver SCI/FRT on-chip interrupts from those priorities/vectors.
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
pub struct Cps3Sh7604IntcState {
    icr_configuration: u16,
    iprb: u16,
    vcra: u16,
    vcrb: u16,
    vcrc: u16,
    vcrd: u16,
}

impl Cps3Sh7604IntcState {
    /// Returns the retained ICR configuration bits (NMIE at bit 8 and VECMD at bit 0).
    pub const fn icr_configuration(self) -> u16 {
        self.icr_configuration
    }

    /// Returns whether the board would have to provide external D7-D0 vector data at acceptance.
    pub const fn external_vector_mode(self) -> bool {
        self.icr_configuration & ICR_VECMD_BIT != 0
    }

    /// Returns the retained NMI-edge-select configuration bit.
    pub const fn nmi_edge_select_enabled(self) -> bool {
        self.icr_configuration & ICR_NMIE_BIT != 0
    }

    /// Returns the retained IPRB value (SCI/FRT priority nibbles in the high byte).
    pub const fn iprb(self) -> u16 {
        self.iprb
    }

    /// Returns the retained VCRA value.
    pub const fn vcra(self) -> u16 {
        self.vcra
    }

    /// Returns the retained VCRB value.
    pub const fn vcrb(self) -> u16 {
        self.vcrb
    }

    /// Returns the retained VCRC value (FRT input-capture / output-compare vectors).
    pub const fn vcrc(self) -> u16 {
        self.vcrc
    }

    /// Returns the retained VCRD value (FRT overflow vector in the high byte).
    pub const fn vcrd(self) -> u16 {
        self.vcrd
    }
}

/// One board-level result of resolving currently asserted external IRL sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cps3Sh7604InterruptResolution {
    None,
    AutoVector(Sh2MaskableInterrupt),
    ExternalVectorRequired { priority: u8 },
}

#[derive(Debug, Default, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3Sh7604Intc {
    icr_configuration: u16,
    iprb: u16,
    vcra: u16,
    vcrb: u16,
    vcrc: u16,
    vcrd: u16,
}

impl Cps3Sh7604Intc {
    pub(crate) const fn state(&self) -> Cps3Sh7604IntcState {
        Cps3Sh7604IntcState {
            icr_configuration: self.icr_configuration,
            iprb: self.iprb,
            vcra: self.vcra,
            vcrb: self.vcrb,
            vcrc: self.vcrc,
            vcrd: self.vcrd,
        }
    }

    pub(crate) fn read_u8(&self, address: u32) -> Option<u8> {
        match address {
            CPS3_SH7604_INTC_ICR_ADDRESS => Some((self.icr_configuration >> 8) as u8),
            address if address == CPS3_SH7604_INTC_ICR_ADDRESS + 1 => {
                Some(self.icr_configuration as u8)
            }
            _ => self.read_iprb_vcr_u16(address & !1).map(|value| {
                if address & 1 == 0 {
                    (value >> 8) as u8
                } else {
                    value as u8
                }
            }),
        }
    }

    pub(crate) const fn read_u16(&self, address: u32) -> Option<u16> {
        if address == CPS3_SH7604_INTC_ICR_ADDRESS {
            Some(self.icr_configuration)
        } else {
            self.read_iprb_vcr_u16(address)
        }
    }

    pub(crate) fn write_u8(&mut self, address: u32, value: u8) -> bool {
        let bit = match address {
            CPS3_SH7604_INTC_ICR_ADDRESS => Some(ICR_NMIE_BIT),
            address if address == CPS3_SH7604_INTC_ICR_ADDRESS + 1 => Some(ICR_VECMD_BIT),
            _ => None,
        };
        if let Some(bit) = bit {
            if value & 1 == 0 {
                self.icr_configuration &= !bit;
            } else {
                self.icr_configuration |= bit;
            }
            return true;
        }

        let word_address = address & !1;
        let Some(current) = self.read_iprb_vcr_u16(word_address) else {
            return false;
        };
        let next = if address & 1 == 0 {
            (current & 0x00ff) | (u16::from(value) << 8)
        } else {
            (current & 0xff00) | u16::from(value)
        };
        self.write_iprb_vcr_u16(word_address, next)
    }

    pub(crate) fn write_u16(&mut self, address: u32, value: u16) -> bool {
        if address == CPS3_SH7604_INTC_ICR_ADDRESS {
            self.icr_configuration = value & ICR_CONFIGURATION_MASK;
            return true;
        }
        self.write_iprb_vcr_u16(address, value)
    }

    const fn read_iprb_vcr_u16(&self, address: u32) -> Option<u16> {
        match address {
            CPS3_SH7604_INTC_IPRB_ADDRESS => Some(self.iprb),
            CPS3_SH7604_INTC_VCRA_ADDRESS => Some(self.vcra),
            CPS3_SH7604_INTC_VCRB_ADDRESS => Some(self.vcrb),
            CPS3_SH7604_INTC_VCRC_ADDRESS => Some(self.vcrc),
            CPS3_SH7604_INTC_VCRD_ADDRESS => Some(self.vcrd),
            _ => None,
        }
    }

    fn write_iprb_vcr_u16(&mut self, address: u32, value: u16) -> bool {
        match address {
            CPS3_SH7604_INTC_IPRB_ADDRESS => {
                self.iprb = value & IPRB_READBACK_MASK;
                true
            }
            CPS3_SH7604_INTC_VCRA_ADDRESS => {
                self.vcra = value & VCR_READBACK_MASK;
                true
            }
            CPS3_SH7604_INTC_VCRB_ADDRESS => {
                self.vcrb = value & VCR_READBACK_MASK;
                true
            }
            CPS3_SH7604_INTC_VCRC_ADDRESS => {
                self.vcrc = value & VCR_READBACK_MASK;
                true
            }
            CPS3_SH7604_INTC_VCRD_ADDRESS => {
                self.vcrd = value & VCRD_READBACK_MASK;
                true
            }
            _ => false,
        }
    }

    /// Resolves asserted CPS-3 source latches as SH7604 external IRL requests.
    ///
    /// With VECMD clear, SH7604 uses its documented autovector mapping. With VECMD set, the board
    /// must supply external D7-D0 data at acceptance, so this bounded implementation reports the
    /// missing dependency instead of inventing a vector or falling back to autovector mode.
    pub(crate) fn resolve_pending_irl(
        &self,
        sources: Cps3IrqState,
    ) -> Cps3Sh7604InterruptResolution {
        let Some(priority) = highest_asserted_irl_priority(sources) else {
            return Cps3Sh7604InterruptResolution::None;
        };
        if self.state().external_vector_mode() {
            return Cps3Sh7604InterruptResolution::ExternalVectorRequired { priority };
        }
        let request = match Sh2MaskableInterrupt::autovector(priority) {
            Ok(request) => request,
            Err(_) => return Cps3Sh7604InterruptResolution::None,
        };
        Cps3Sh7604InterruptResolution::AutoVector(request)
    }
}

fn highest_asserted_irl_priority(sources: Cps3IrqState) -> Option<u8> {
    for (line, priority) in [
        (Cps3IrqAckLine::Irq14, 14),
        (Cps3IrqAckLine::Irq12, 12),
        (Cps3IrqAckLine::Irq10, 10),
        (Cps3IrqAckLine::Irq6, 6),
    ] {
        if sources.is_asserted(line) {
            return Some(priority);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::irq_ack::Cps3IrqLines;

    #[test]
    fn icr_preserves_only_exact_byte_and_word_configuration_lanes() {
        let mut intc = Cps3Sh7604Intc::default();

        assert_eq!(intc.read_u16(CPS3_SH7604_INTC_ICR_ADDRESS), Some(0));
        assert!(intc.write_u8(CPS3_SH7604_INTC_ICR_ADDRESS, 0xff));
        assert!(intc.state().nmi_edge_select_enabled());
        assert!(!intc.state().external_vector_mode());
        assert_eq!(intc.read_u8(CPS3_SH7604_INTC_ICR_ADDRESS), Some(1));
        assert_eq!(intc.read_u8(CPS3_SH7604_INTC_ICR_ADDRESS + 1), Some(0));

        assert!(intc.write_u8(CPS3_SH7604_INTC_ICR_ADDRESS + 1, 1));
        assert_eq!(intc.read_u16(CPS3_SH7604_INTC_ICR_ADDRESS), Some(0x0101));
        assert!(intc.write_u16(CPS3_SH7604_INTC_ICR_ADDRESS, 0xffff));
        assert_eq!(intc.state().icr_configuration(), 0x0101);
        assert!(!intc.write_u8(CPS3_SH7604_INTC_ICR_ADDRESS + 2, 1));
        assert!(!intc.write_u16(CPS3_SH7604_INTC_ICR_ADDRESS + 2, 1));
    }

    #[test]
    fn vcrc_retains_seven_bit_vector_lanes_for_byte_and_word_access() {
        let mut intc = Cps3Sh7604Intc::default();

        assert_eq!(intc.read_u16(CPS3_SH7604_INTC_VCRC_ADDRESS), Some(0));
        assert!(intc.write_u16(CPS3_SH7604_INTC_VCRC_ADDRESS, 0xffff));
        assert_eq!(intc.read_u16(CPS3_SH7604_INTC_VCRC_ADDRESS), Some(0x7f7f));
        assert_eq!(intc.state().vcrc(), 0x7f7f);

        assert!(intc.write_u8(CPS3_SH7604_INTC_VCRC_ADDRESS, 0x91));
        assert!(intc.write_u8(CPS3_SH7604_INTC_VCRC_ADDRESS + 1, 0xa2));
        assert_eq!(intc.read_u8(CPS3_SH7604_INTC_VCRC_ADDRESS), Some(0x11));
        assert_eq!(intc.read_u8(CPS3_SH7604_INTC_VCRC_ADDRESS + 1), Some(0x22));
        assert_eq!(intc.read_u16(CPS3_SH7604_INTC_VCRC_ADDRESS), Some(0x1122));

        assert!(intc.write_u16(CPS3_SH7604_INTC_IPRB_ADDRESS, 0xabcd));
        assert_eq!(intc.read_u16(CPS3_SH7604_INTC_IPRB_ADDRESS), Some(0xab00));
        assert!(intc.write_u16(CPS3_SH7604_INTC_VCRD_ADDRESS, 0xffff));
        assert_eq!(intc.read_u16(CPS3_SH7604_INTC_VCRD_ADDRESS), Some(0x7f00));
        assert!(!intc.write_u16(CPS3_SH7604_INTC_IPRB_VCR_END_EXCLUSIVE_ADDRESS, 1));
    }

    #[test]
    fn autovector_mode_selects_the_highest_asserted_external_irl() {
        let intc = Cps3Sh7604Intc::default();
        let mut lines = Cps3IrqLines::default();
        lines.assert(Cps3IrqAckLine::Irq10);
        lines.assert(Cps3IrqAckLine::Irq12);

        let Cps3Sh7604InterruptResolution::AutoVector(request) =
            intc.resolve_pending_irl(lines.state())
        else {
            panic!("VECMD reset state must autovector the highest pending line");
        };
        assert_eq!(request.priority(), 12);
        assert_eq!(request.vector(), 0x46);
    }

    #[test]
    fn external_vector_mode_never_guesses_a_vector() {
        let mut intc = Cps3Sh7604Intc::default();
        let mut lines = Cps3IrqLines::default();
        lines.assert(Cps3IrqAckLine::Irq10);
        assert!(intc.write_u8(CPS3_SH7604_INTC_ICR_ADDRESS + 1, 1));

        assert_eq!(
            intc.resolve_pending_irl(lines.state()),
            Cps3Sh7604InterruptResolution::ExternalVectorRequired { priority: 10 }
        );
    }
}
