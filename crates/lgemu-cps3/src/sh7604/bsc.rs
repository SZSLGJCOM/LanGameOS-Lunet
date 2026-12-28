//! Bounded SH7604 bus-state-controller register block.
//!
//! This block retains register state and exact big-endian byte lanes only. It does not alter host
//! memory timing, refresh RAM, advance the refresh timer, or change the CPS-3 CPU bus topology.

/// SH7604 bus-control register 1 base address.
pub const CPS3_SH7604_BCR1_ADDRESS: u32 = 0xffff_ffe0;
/// SH7604 bus-control register 2 base address.
pub const CPS3_SH7604_BCR2_ADDRESS: u32 = 0xffff_ffe4;
/// SH7604 wait-control register base address.
pub const CPS3_SH7604_WCR_ADDRESS: u32 = 0xffff_ffe8;
/// SH7604 memory-control register base address.
pub const CPS3_SH7604_MCR_ADDRESS: u32 = 0xffff_ffec;
/// SH7604 refresh-timer control/status register base address.
pub const CPS3_SH7604_RTCSR_ADDRESS: u32 = 0xffff_fff0;
/// SH7604 refresh-timer counter register base address.
pub const CPS3_SH7604_RTCNT_ADDRESS: u32 = 0xffff_fff4;
/// SH7604 refresh-time constant register base address.
pub const CPS3_SH7604_RTCOR_ADDRESS: u32 = 0xffff_fff8;
/// First address after the bounded SH7604 BSC register block.
pub const CPS3_SH7604_BSC_END_EXCLUSIVE_ADDRESS: u32 = 0xffff_fffc;
/// Each BSC register occupies one aligned longword aperture.
pub const CPS3_SH7604_BSC_REGISTER_WIDTH_BYTES: u32 = 4;

const BCR_DWORD_UNLOCK: u16 = 0xa55a;
const BCR1_READBACK_MASK: u16 = 0x1ff7;
const MCR_READBACK_MASK: u32 = !0x0000_0103;
const RTCSR_READBACK_MASK: u8 = 0xf8;
// SH7604 hardware-manual reset readback values for the modeled BSC registers.
const BCR1_RESET_VALUE: u16 = 0x03f0;
const BCR2_RESET_VALUE: u16 = 0x00fc;
const WCR_RESET_VALUE: u32 = 0x0000_aaff;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BscRegister {
    Bcr1,
    Bcr2,
    Wcr,
    Mcr,
    Rtcsr,
    Rtcnt,
    Rtcor,
}

/// CPU-visible state of the bounded SH7604 bus-state-controller register block.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3Sh7604BscState {
    bcr1: u16,
    bcr2: u16,
    wcr: u32,
    mcr: u32,
    rtcsr: u8,
    rtcnt: u8,
    rtcor: u8,
}

impl Cps3Sh7604BscState {
    pub const fn bcr1(self) -> u16 {
        self.bcr1
    }

    pub const fn bcr2(self) -> u16 {
        self.bcr2
    }

    pub const fn wcr(self) -> u32 {
        self.wcr
    }

    pub const fn mcr(self) -> u32 {
        self.mcr
    }

    pub const fn rtcsr(self) -> u8 {
        self.rtcsr
    }

    pub const fn rtcnt(self) -> u8 {
        self.rtcnt
    }

    pub const fn rtcor(self) -> u8 {
        self.rtcor
    }
}

#[derive(Debug, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3Sh7604Bsc {
    bcr1: u16,
    bcr2: u16,
    wcr: u32,
    mcr: u32,
    rtcsr: u8,
    rtcnt: u8,
    rtcor: u8,
}

impl Default for Cps3Sh7604Bsc {
    fn default() -> Self {
        Self {
            bcr1: BCR1_RESET_VALUE,
            bcr2: BCR2_RESET_VALUE,
            wcr: WCR_RESET_VALUE,
            mcr: 0,
            rtcsr: 0,
            rtcnt: 0,
            rtcor: 0,
        }
    }
}

impl Cps3Sh7604Bsc {
    pub(crate) const fn state(&self) -> Cps3Sh7604BscState {
        Cps3Sh7604BscState {
            bcr1: self.bcr1 & BCR1_READBACK_MASK,
            bcr2: self.bcr2,
            wcr: self.wcr,
            mcr: self.mcr & MCR_READBACK_MASK,
            rtcsr: self.rtcsr & RTCSR_READBACK_MASK,
            rtcnt: self.rtcnt,
            rtcor: self.rtcor,
        }
    }

    pub(crate) fn read_u8(&self, address: u32) -> Option<u8> {
        let (register, lane) = register_and_lane(address)?;
        Some(self.readback(register).to_be_bytes()[lane])
    }

    pub(crate) fn read_u16(&self, address: u32) -> Option<u16> {
        if address & 1 != 0 || !contains_span(address, 2) {
            return None;
        }
        Some(u16::from_be_bytes([
            self.read_u8(address)?,
            self.read_u8(address + 1)?,
        ]))
    }

    pub(crate) fn read_u32(&self, address: u32) -> Option<u32> {
        if address & 3 != 0 || !contains_span(address, 4) {
            return None;
        }
        Some(u32::from_be_bytes([
            self.read_u8(address)?,
            self.read_u8(address + 1)?,
            self.read_u8(address + 2)?,
            self.read_u8(address + 3)?,
        ]))
    }

    pub(crate) fn write_u8(&mut self, address: u32, value: u8) -> bool {
        let Some((register, lane)) = register_and_lane(address) else {
            return false;
        };
        match register {
            BscRegister::Bcr1 if lane >= 2 => {
                let mut bytes = self.bcr1.to_be_bytes();
                bytes[lane - 2] = value;
                self.bcr1 = u16::from_be_bytes(bytes);
            }
            BscRegister::Bcr2 if lane >= 2 => {
                let mut bytes = self.bcr2.to_be_bytes();
                bytes[lane - 2] = value;
                self.bcr2 = u16::from_be_bytes(bytes);
            }
            BscRegister::Bcr1 | BscRegister::Bcr2 => {}
            BscRegister::Wcr => write_u32_lane(&mut self.wcr, lane, value),
            BscRegister::Mcr => write_u32_lane(&mut self.mcr, lane, value),
            BscRegister::Rtcsr if lane == 3 => self.rtcsr = value,
            BscRegister::Rtcnt if lane == 3 => self.rtcnt = value,
            BscRegister::Rtcor if lane == 3 => self.rtcor = value,
            BscRegister::Rtcsr | BscRegister::Rtcnt | BscRegister::Rtcor => {}
        }
        true
    }

    pub(crate) fn write_u16(&mut self, address: u32, value: u16) -> bool {
        if address & 1 != 0 || !contains_span(address, 2) {
            return false;
        }
        let bytes = value.to_be_bytes();
        self.write_u8(address, bytes[0]) && self.write_u8(address + 1, bytes[1])
    }

    pub(crate) fn write_u32(&mut self, address: u32, value: u32) -> bool {
        if address & 3 != 0 || !contains_span(address, 4) {
            return false;
        }
        match register_and_lane(address).map(|(register, _)| register) {
            Some(BscRegister::Bcr1) => {
                if value.to_be_bytes()[0..2] == BCR_DWORD_UNLOCK.to_be_bytes() {
                    self.bcr1 = value as u16;
                }
                true
            }
            Some(BscRegister::Bcr2) => {
                if value.to_be_bytes()[0..2] == BCR_DWORD_UNLOCK.to_be_bytes() {
                    self.bcr2 = value as u16;
                }
                true
            }
            Some(_) => {
                let bytes = value.to_be_bytes();
                self.write_u8(address, bytes[0])
                    && self.write_u8(address + 1, bytes[1])
                    && self.write_u8(address + 2, bytes[2])
                    && self.write_u8(address + 3, bytes[3])
            }
            None => false,
        }
    }

    const fn readback(&self, register: BscRegister) -> u32 {
        match register {
            BscRegister::Bcr1 => (self.bcr1 & BCR1_READBACK_MASK) as u32,
            BscRegister::Bcr2 => self.bcr2 as u32,
            BscRegister::Wcr => self.wcr,
            BscRegister::Mcr => self.mcr & MCR_READBACK_MASK,
            BscRegister::Rtcsr => (self.rtcsr & RTCSR_READBACK_MASK) as u32,
            BscRegister::Rtcnt => self.rtcnt as u32,
            BscRegister::Rtcor => self.rtcor as u32,
        }
    }
}

fn register_and_lane(address: u32) -> Option<(BscRegister, usize)> {
    if !contains_span(address, 1) {
        return None;
    }
    let offset = address - CPS3_SH7604_BCR1_ADDRESS;
    let register = match offset / CPS3_SH7604_BSC_REGISTER_WIDTH_BYTES {
        0 => BscRegister::Bcr1,
        1 => BscRegister::Bcr2,
        2 => BscRegister::Wcr,
        3 => BscRegister::Mcr,
        4 => BscRegister::Rtcsr,
        5 => BscRegister::Rtcnt,
        6 => BscRegister::Rtcor,
        _ => return None,
    };
    Some((
        register,
        (offset % CPS3_SH7604_BSC_REGISTER_WIDTH_BYTES) as usize,
    ))
}

fn contains_span(address: u32, byte_len: u32) -> bool {
    let start = u64::from(address);
    let end = start + u64::from(byte_len);
    u64::from(CPS3_SH7604_BCR1_ADDRESS) <= start
        && end <= u64::from(CPS3_SH7604_BSC_END_EXCLUSIVE_ADDRESS)
}

fn write_u32_lane(register: &mut u32, lane: usize, value: u8) {
    let mut bytes = register.to_be_bytes();
    bytes[lane] = value;
    *register = u32::from_be_bytes(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bcr_longword_unlock_and_low_word_lanes_are_explicit() {
        let mut bsc = Cps3Sh7604Bsc::default();

        assert_eq!(
            bsc.read_u32(CPS3_SH7604_BCR1_ADDRESS),
            Some(u32::from(BCR1_RESET_VALUE))
        );
        assert!(bsc.write_u32(CPS3_SH7604_BCR1_ADDRESS, 0x0000_1234));
        assert_eq!(
            bsc.read_u32(CPS3_SH7604_BCR1_ADDRESS),
            Some(u32::from(BCR1_RESET_VALUE))
        );
        assert!(bsc.write_u32(CPS3_SH7604_BCR1_ADDRESS, 0xa55a_ffff));
        assert_eq!(bsc.read_u32(CPS3_SH7604_BCR1_ADDRESS), Some(0x0000_1ff7));
        assert!(bsc.write_u16(CPS3_SH7604_BCR2_ADDRESS + 2, 0x1234));
        assert_eq!(bsc.read_u16(CPS3_SH7604_BCR2_ADDRESS), Some(0));
        assert_eq!(bsc.read_u16(CPS3_SH7604_BCR2_ADDRESS + 2), Some(0x1234));
        assert!(bsc.write_u8(CPS3_SH7604_BCR2_ADDRESS + 2, 0xab));
        assert_eq!(bsc.state().bcr2(), 0xab34);
    }

    #[test]
    fn reset_readbacks_match_the_modeled_sh7604_bsc_register_defaults() {
        let bsc = Cps3Sh7604Bsc::default();

        assert_eq!(bsc.state().bcr1(), BCR1_RESET_VALUE);
        assert_eq!(bsc.state().bcr2(), BCR2_RESET_VALUE);
        assert_eq!(bsc.state().wcr(), WCR_RESET_VALUE);
        assert_eq!(bsc.state().mcr(), 0);
        assert_eq!(bsc.state().rtcsr(), 0);
        assert_eq!(bsc.state().rtcnt(), 0);
        assert_eq!(bsc.state().rtcor(), 0);
    }

    #[test]
    fn full_width_and_low_byte_registers_preserve_their_documented_lanes() {
        let mut bsc = Cps3Sh7604Bsc::default();

        assert!(bsc.write_u32(CPS3_SH7604_WCR_ADDRESS, 0x1234_5678));
        assert!(bsc.write_u16(CPS3_SH7604_WCR_ADDRESS, 0xabcd));
        assert!(bsc.write_u8(CPS3_SH7604_WCR_ADDRESS + 3, 0xef));
        assert_eq!(bsc.state().wcr(), 0xabcd_56ef);

        assert!(bsc.write_u32(CPS3_SH7604_MCR_ADDRESS, u32::MAX));
        assert_eq!(bsc.read_u32(CPS3_SH7604_MCR_ADDRESS), Some(!0x0000_0103));

        assert!(bsc.write_u32(CPS3_SH7604_RTCSR_ADDRESS, 0x1122_33ff));
        assert!(bsc.write_u16(CPS3_SH7604_RTCNT_ADDRESS + 2, 0xa55a));
        assert!(bsc.write_u8(CPS3_SH7604_RTCOR_ADDRESS + 3, 0x77));
        assert_eq!(bsc.state().rtcsr(), 0xf8);
        assert_eq!(bsc.state().rtcnt(), 0x5a);
        assert_eq!(bsc.state().rtcor(), 0x77);
        assert_eq!(bsc.read_u16(CPS3_SH7604_RTCSR_ADDRESS), Some(0));
        assert_eq!(bsc.read_u16(CPS3_SH7604_RTCSR_ADDRESS + 2), Some(0x00f8));
    }

    #[test]
    fn accesses_must_be_aligned_and_wholly_inside_the_bsc_block() {
        let mut bsc = Cps3Sh7604Bsc::default();

        assert_eq!(bsc.read_u8(CPS3_SH7604_BCR1_ADDRESS - 1), None);
        assert_eq!(bsc.read_u16(CPS3_SH7604_BCR1_ADDRESS + 1), None);
        assert_eq!(bsc.read_u32(CPS3_SH7604_BCR1_ADDRESS + 2), None);
        assert_eq!(bsc.read_u8(CPS3_SH7604_BSC_END_EXCLUSIVE_ADDRESS), None);
        assert!(!bsc.write_u16(CPS3_SH7604_BSC_END_EXCLUSIVE_ADDRESS, 0));
        assert!(!bsc.write_u32(CPS3_SH7604_BSC_END_EXCLUSIVE_ADDRESS, 0));
    }
}
