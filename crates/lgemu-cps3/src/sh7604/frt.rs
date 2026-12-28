//! Bounded SH7604 free-running timer (FRT) register window used by the CPS-3 main CPU.
//!
//! This retains the publicly documented TIER/FTCSR/FRC/OCRA-B/TCR/TOCR/FICR lanes at
//! 0xfffffe10 so SIMM boot code can configure them. It does not advance FRC, compare-match,
//! input-capture, or raise on-chip FRT interrupts.

/// SH7604 FRT TIER address.
pub const CPS3_SH7604_FRT_TIER_ADDRESS: u32 = 0xffff_fe10;
/// SH7604 FRT FTCSR address.
pub const CPS3_SH7604_FRT_FTCSR_ADDRESS: u32 = 0xffff_fe11;
/// SH7604 FRT free-running counter base address.
pub const CPS3_SH7604_FRT_FRC_ADDRESS: u32 = 0xffff_fe12;
/// SH7604 FRT output-compare register window base address (OCRA or OCRB via TOCR.OCRS).
pub const CPS3_SH7604_FRT_OCR_ADDRESS: u32 = 0xffff_fe14;
/// SH7604 FRT TCR address.
pub const CPS3_SH7604_FRT_TCR_ADDRESS: u32 = 0xffff_fe16;
/// SH7604 FRT TOCR address.
pub const CPS3_SH7604_FRT_TOCR_ADDRESS: u32 = 0xffff_fe17;
/// SH7604 FRT input-capture register base address (read-only).
pub const CPS3_SH7604_FRT_FICR_ADDRESS: u32 = 0xffff_fe18;
/// First address after the bounded FRT window.
pub const CPS3_SH7604_FRT_END_EXCLUSIVE_ADDRESS: u32 = 0xffff_fe1a;

const TIER_RESERVED_ONE_BIT: u8 = 0x01;
const TIER_CONFIGURATION_MASK: u8 = 0x8e;
const FTCSR_FLAG_MASK: u8 = 0x8e;
const FTCSR_CCLRA_BIT: u8 = 0x01;
const TCR_READBACK_MASK: u8 = 0x83;
const TOCR_CONFIGURATION_MASK: u8 = 0x13;
const TOCR_RESERVED_ONES: u8 = 0xe0;
const TOCR_OCRS_BIT: u8 = 0x10;

/// Observable state of the bounded SH7604 FRT register window.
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
pub struct Cps3Sh7604FrtState {
    tier: u8,
    ftcsr: u8,
    frc: u16,
    ocra: u16,
    ocrb: u16,
    tcr: u8,
    tocr: u8,
    ficr: u16,
}

impl Cps3Sh7604FrtState {
    pub const fn tier(self) -> u8 {
        self.tier
    }
    pub const fn ftcsr(self) -> u8 {
        self.ftcsr
    }
    pub const fn frc(self) -> u16 {
        self.frc
    }
    pub const fn ocra(self) -> u16 {
        self.ocra
    }
    pub const fn ocrb(self) -> u16 {
        self.ocrb
    }
    pub const fn tcr(self) -> u8 {
        self.tcr
    }
    pub const fn tocr(self) -> u8 {
        self.tocr
    }
    pub const fn ficr(self) -> u16 {
        self.ficr
    }
}

#[derive(Debug, Default, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3Sh7604Frt {
    tier: u8,
    ftcsr: u8,
    frc: u16,
    ocra: u16,
    ocrb: u16,
    tcr: u8,
    tocr: u8,
    ficr: u16,
}

impl Cps3Sh7604Frt {
    pub(crate) const fn state(&self) -> Cps3Sh7604FrtState {
        Cps3Sh7604FrtState {
            tier: self.tier_readback(),
            ftcsr: self.ftcsr,
            frc: self.frc,
            ocra: self.ocra,
            ocrb: self.ocrb,
            tcr: self.tcr,
            tocr: self.tocr_readback(),
            ficr: self.ficr,
        }
    }

    pub(crate) fn read_u8(&self, address: u32) -> Option<u8> {
        match address {
            CPS3_SH7604_FRT_TIER_ADDRESS => Some(self.tier_readback()),
            CPS3_SH7604_FRT_FTCSR_ADDRESS => Some(self.ftcsr),
            address if address == CPS3_SH7604_FRT_FRC_ADDRESS => Some((self.frc >> 8) as u8),
            address if address == CPS3_SH7604_FRT_FRC_ADDRESS + 1 => Some(self.frc as u8),
            address if address == CPS3_SH7604_FRT_OCR_ADDRESS => {
                Some((self.active_ocr() >> 8) as u8)
            }
            address if address == CPS3_SH7604_FRT_OCR_ADDRESS + 1 => Some(self.active_ocr() as u8),
            CPS3_SH7604_FRT_TCR_ADDRESS => Some(self.tcr),
            CPS3_SH7604_FRT_TOCR_ADDRESS => Some(self.tocr_readback()),
            address if address == CPS3_SH7604_FRT_FICR_ADDRESS => Some((self.ficr >> 8) as u8),
            address if address == CPS3_SH7604_FRT_FICR_ADDRESS + 1 => Some(self.ficr as u8),
            _ => None,
        }
    }

    pub(crate) fn read_u16(&self, address: u32) -> Option<u16> {
        match address {
            CPS3_SH7604_FRT_FRC_ADDRESS => Some(self.frc),
            CPS3_SH7604_FRT_OCR_ADDRESS => Some(self.active_ocr()),
            CPS3_SH7604_FRT_FICR_ADDRESS => Some(self.ficr),
            CPS3_SH7604_FRT_TIER_ADDRESS => {
                Some(u16::from_be_bytes([self.tier_readback(), self.ftcsr]))
            }
            CPS3_SH7604_FRT_TCR_ADDRESS => {
                Some(u16::from_be_bytes([self.tcr, self.tocr_readback()]))
            }
            _ => None,
        }
    }

    pub(crate) fn write_u8(&mut self, address: u32, value: u8) -> bool {
        match address {
            CPS3_SH7604_FRT_TIER_ADDRESS => {
                self.tier = value & TIER_CONFIGURATION_MASK;
                true
            }
            CPS3_SH7604_FRT_FTCSR_ADDRESS => {
                // Status flags are cleared by writing 0; CCLRA is retained from the write.
                let kept_flags = self.ftcsr & value & FTCSR_FLAG_MASK;
                self.ftcsr = (value & FTCSR_CCLRA_BIT) | kept_flags;
                true
            }
            address if address == CPS3_SH7604_FRT_FRC_ADDRESS => {
                self.frc = (self.frc & 0x00ff) | (u16::from(value) << 8);
                true
            }
            address if address == CPS3_SH7604_FRT_FRC_ADDRESS + 1 => {
                self.frc = (self.frc & 0xff00) | u16::from(value);
                true
            }
            address if address == CPS3_SH7604_FRT_OCR_ADDRESS => {
                let ocr = self.active_ocr_mut();
                *ocr = (*ocr & 0x00ff) | (u16::from(value) << 8);
                true
            }
            address if address == CPS3_SH7604_FRT_OCR_ADDRESS + 1 => {
                let ocr = self.active_ocr_mut();
                *ocr = (*ocr & 0xff00) | u16::from(value);
                true
            }
            CPS3_SH7604_FRT_TCR_ADDRESS => {
                self.tcr = value & TCR_READBACK_MASK;
                true
            }
            CPS3_SH7604_FRT_TOCR_ADDRESS => {
                self.tocr = value & TOCR_CONFIGURATION_MASK;
                true
            }
            address
                if address == CPS3_SH7604_FRT_FICR_ADDRESS
                    || address == CPS3_SH7604_FRT_FICR_ADDRESS + 1 =>
            {
                // FICR is read-only; accept and discard writes.
                true
            }
            _ => false,
        }
    }

    pub(crate) fn write_u16(&mut self, address: u32, value: u16) -> bool {
        match address {
            CPS3_SH7604_FRT_FRC_ADDRESS => {
                self.frc = value;
                true
            }
            CPS3_SH7604_FRT_OCR_ADDRESS => {
                *self.active_ocr_mut() = value;
                true
            }
            CPS3_SH7604_FRT_TIER_ADDRESS => {
                let bytes = value.to_be_bytes();
                self.write_u8(CPS3_SH7604_FRT_TIER_ADDRESS, bytes[0])
                    && self.write_u8(CPS3_SH7604_FRT_FTCSR_ADDRESS, bytes[1])
            }
            CPS3_SH7604_FRT_TCR_ADDRESS => {
                let bytes = value.to_be_bytes();
                self.write_u8(CPS3_SH7604_FRT_TCR_ADDRESS, bytes[0])
                    && self.write_u8(CPS3_SH7604_FRT_TOCR_ADDRESS, bytes[1])
            }
            CPS3_SH7604_FRT_FICR_ADDRESS => true,
            _ => false,
        }
    }

    const fn tier_readback(&self) -> u8 {
        (self.tier & TIER_CONFIGURATION_MASK) | TIER_RESERVED_ONE_BIT
    }

    const fn tocr_readback(&self) -> u8 {
        (self.tocr & TOCR_CONFIGURATION_MASK) | TOCR_RESERVED_ONES
    }

    const fn active_ocr(&self) -> u16 {
        if self.tocr & TOCR_OCRS_BIT != 0 {
            self.ocrb
        } else {
            self.ocra
        }
    }

    fn active_ocr_mut(&mut self) -> &mut u16 {
        if self.tocr & TOCR_OCRS_BIT != 0 {
            &mut self.ocrb
        } else {
            &mut self.ocra
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcr_and_tocr_use_documented_readback_masks() {
        let mut frt = Cps3Sh7604Frt::default();
        assert_eq!(frt.read_u8(CPS3_SH7604_FRT_TCR_ADDRESS), Some(0));
        assert!(frt.write_u8(CPS3_SH7604_FRT_TCR_ADDRESS, 0xff));
        assert_eq!(frt.read_u8(CPS3_SH7604_FRT_TCR_ADDRESS), Some(0x83));
        assert!(frt.write_u8(CPS3_SH7604_FRT_TOCR_ADDRESS, 0xff));
        assert_eq!(frt.read_u8(CPS3_SH7604_FRT_TOCR_ADDRESS), Some(0xf3));
        assert_eq!(frt.read_u8(CPS3_SH7604_FRT_TIER_ADDRESS), Some(0x01));
        assert!(frt.write_u8(CPS3_SH7604_FRT_TIER_ADDRESS, 0xff));
        assert_eq!(frt.read_u8(CPS3_SH7604_FRT_TIER_ADDRESS), Some(0x8f));
        assert!(frt.write_u16(CPS3_SH7604_FRT_FRC_ADDRESS, 0x1234));
        assert_eq!(frt.read_u16(CPS3_SH7604_FRT_FRC_ADDRESS), Some(0x1234));
        assert!(!frt.write_u8(CPS3_SH7604_FRT_END_EXCLUSIVE_ADDRESS, 1));
    }
}
