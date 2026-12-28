//! Bounded CPS-3 digital input and cabinet-output ports.

use lgemu_sh2::Sh2Endianness;

pub const CPS3_INPUTS_ADDRESS: u32 = 0x0500_0000;
pub const CPS3_INPUTS_END_EXCLUSIVE_ADDRESS: u32 = 0x0500_0004;
pub const CPS3_EXTRA_INPUTS_ADDRESS: u32 = 0x0500_0004;
pub const CPS3_EXTRA_INPUTS_END_EXCLUSIVE_ADDRESS: u32 = 0x0500_0008;
pub const CPS3_OUTPORT_ADDRESS: u32 = 0x0500_0008;
pub const CPS3_OUTPORT_END_EXCLUSIVE_ADDRESS: u32 = 0x0500_000a;
pub const CPS3_DEV_DIPSW_BASE_ADDRESS: u32 = 0x0500_0a00;
pub const CPS3_DEV_DIPSW_END_EXCLUSIVE_ADDRESS: u32 = 0x0500_0a20;

/// Caller-controlled digital input values and cabinet-output checkpoint.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3IoState {
    inputs: u32,
    extra_inputs: u32,
    outport_low: u8,
    outport_write_count: u32,
    coin_lockout: [bool; 2],
    coin_counter_line: [bool; 2],
    coin_counter_pulses: [u32; 2],
}

impl Default for Cps3IoState {
    fn default() -> Self {
        Self {
            inputs: u32::MAX,
            extra_inputs: u32::MAX,
            outport_low: 0,
            outport_write_count: 0,
            coin_lockout: [true; 2],
            coin_counter_line: [false; 2],
            coin_counter_pulses: [0; 2],
        }
    }
}

impl Cps3IoState {
    pub const fn inputs(self) -> u32 {
        self.inputs
    }

    pub const fn extra_inputs(self) -> u32 {
        self.extra_inputs
    }

    pub const fn outport_low(self) -> u8 {
        self.outport_low
    }

    pub const fn outport_write_count(self) -> u32 {
        self.outport_write_count
    }

    pub const fn coin_lockout(self) -> [bool; 2] {
        self.coin_lockout
    }

    pub const fn coin_counter_line(self) -> [bool; 2] {
        self.coin_counter_line
    }

    pub const fn coin_counter_pulses(self) -> [u32; 2] {
        self.coin_counter_pulses
    }
}

#[derive(Default, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3Io {
    state: Cps3IoState,
}

impl Cps3Io {
    pub(crate) const fn state(&self) -> Cps3IoState {
        self.state
    }

    pub(crate) fn set_inputs(&mut self, inputs: u32, extra_inputs: u32) {
        self.state.inputs = inputs;
        self.state.extra_inputs = extra_inputs;
    }

    pub(crate) fn read_u8(&self, address: u32) -> Option<u8> {
        if dev_dipsw_contains(address, 1, 0) {
            return Some(u8::MAX);
        }
        let (value, offset) = self.input_value_and_offset(address, 1, 0)?;
        Some(value.to_be_bytes()[offset])
    }

    pub(crate) fn read_u16(&self, address: u32, endianness: Sh2Endianness) -> Option<u16> {
        if dev_dipsw_contains(address, 2, 1) {
            return Some(u16::MAX);
        }
        let (value, offset) = self.input_value_and_offset(address, 2, 1)?;
        let bytes = value.to_be_bytes();
        Some(match endianness {
            Sh2Endianness::Big => u16::from_be_bytes([bytes[offset], bytes[offset + 1]]),
            Sh2Endianness::Little => u16::from_le_bytes([bytes[offset], bytes[offset + 1]]),
        })
    }

    pub(crate) fn read_u32(&self, address: u32, endianness: Sh2Endianness) -> Option<u32> {
        if dev_dipsw_contains(address, 4, 3) {
            return Some(u32::MAX);
        }
        let (value, _) = self.input_value_and_offset(address, 4, 3)?;
        Some(match endianness {
            Sh2Endianness::Big => value,
            Sh2Endianness::Little => value.swap_bytes(),
        })
    }

    pub(crate) fn write_u8(&mut self, address: u32, value: u8) -> bool {
        if !(CPS3_OUTPORT_ADDRESS..CPS3_OUTPORT_END_EXCLUSIVE_ADDRESS).contains(&address) {
            return false;
        }
        self.state.outport_write_count = self.state.outport_write_count.saturating_add(1);
        if address == CPS3_OUTPORT_ADDRESS + 1 {
            self.apply_outport_low(value);
        }
        true
    }

    pub(crate) fn write_u16(&mut self, address: u32, bytes: [u8; 2]) -> bool {
        if address != CPS3_OUTPORT_ADDRESS {
            return false;
        }
        self.state.outport_write_count = self.state.outport_write_count.saturating_add(1);
        self.apply_outport_low(bytes[1]);
        true
    }

    fn input_value_and_offset(
        &self,
        address: u32,
        byte_len: usize,
        alignment_mask: u32,
    ) -> Option<(u32, usize)> {
        if address & alignment_mask != 0 {
            return None;
        }
        let byte_len = u32::try_from(byte_len).ok()?;
        let end = address.checked_add(byte_len)?;
        for (base, limit, value) in [
            (
                CPS3_INPUTS_ADDRESS,
                CPS3_INPUTS_END_EXCLUSIVE_ADDRESS,
                self.state.inputs,
            ),
            (
                CPS3_EXTRA_INPUTS_ADDRESS,
                CPS3_EXTRA_INPUTS_END_EXCLUSIVE_ADDRESS,
                self.state.extra_inputs,
            ),
        ] {
            if base <= address && end <= limit {
                return Some((value, (address - base) as usize));
            }
        }
        None
    }

    fn apply_outport_low(&mut self, value: u8) {
        let counter_line = [value & 0x10 != 0, value & 0x20 != 0];
        for (index, line) in counter_line.into_iter().enumerate() {
            if line && !self.state.coin_counter_line[index] {
                self.state.coin_counter_pulses[index] =
                    self.state.coin_counter_pulses[index].saturating_add(1);
            }
        }
        self.state.outport_low = value;
        self.state.coin_lockout = [value & 1 == 0, value & 2 == 0];
        self.state.coin_counter_line = counter_line;
    }
}

fn dev_dipsw_contains(address: u32, byte_len: usize, alignment_mask: u32) -> bool {
    if address & alignment_mask != 0 {
        return false;
    }
    let Ok(byte_len) = u32::try_from(byte_len) else {
        return false;
    };
    address.checked_add(byte_len).is_some_and(|end| {
        CPS3_DEV_DIPSW_BASE_ADDRESS <= address && end <= CPS3_DEV_DIPSW_END_EXCLUSIVE_ADDRESS
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_and_caller_supplied_active_low_inputs_preserve_exact_lanes() {
        let mut io = Cps3Io::default();
        assert_eq!(
            io.read_u32(CPS3_INPUTS_ADDRESS, Sh2Endianness::Big),
            Some(u32::MAX)
        );
        io.set_inputs(0x1122_3344, 0x5566_7788);
        assert_eq!(io.read_u8(CPS3_INPUTS_ADDRESS + 1), Some(0x22));
        assert_eq!(
            io.read_u16(CPS3_INPUTS_ADDRESS + 2, Sh2Endianness::Big),
            Some(0x3344)
        );
        assert_eq!(
            io.read_u32(CPS3_EXTRA_INPUTS_ADDRESS, Sh2Endianness::Big),
            Some(0x5566_7788)
        );
        assert_eq!(io.read_u8(CPS3_EXTRA_INPUTS_END_EXCLUSIVE_ADDRESS), None);
        assert_eq!(
            io.read_u8(CPS3_DEV_DIPSW_END_EXCLUSIVE_ADDRESS - 1),
            Some(0xff)
        );
        assert_eq!(
            io.read_u32(CPS3_DEV_DIPSW_BASE_ADDRESS, Sh2Endianness::Big),
            Some(u32::MAX)
        );
        assert_eq!(io.read_u8(CPS3_DEV_DIPSW_END_EXCLUSIVE_ADDRESS), None);
    }

    #[test]
    fn outport_uses_only_the_low_byte_and_counts_rising_coin_edges() {
        let mut io = Cps3Io::default();
        assert!(io.write_u8(CPS3_OUTPORT_ADDRESS, 0xff));
        assert_eq!(io.state().outport_low(), 0);
        assert_eq!(io.state().outport_write_count(), 1);

        assert!(io.write_u16(CPS3_OUTPORT_ADDRESS, [0xff, 0x31]));
        assert_eq!(io.state().outport_low(), 0x31);
        assert_eq!(io.state().coin_lockout(), [false, true]);
        assert_eq!(io.state().coin_counter_line(), [true, true]);
        assert_eq!(io.state().coin_counter_pulses(), [1, 1]);
        assert_eq!(io.state().outport_write_count(), 2);

        assert!(io.write_u8(CPS3_OUTPORT_ADDRESS + 1, 0x31));
        assert_eq!(io.state().coin_counter_pulses(), [1, 1]);
        assert!(io.write_u8(CPS3_OUTPORT_ADDRESS + 1, 0));
        assert!(io.write_u8(CPS3_OUTPORT_ADDRESS + 1, 0x10));
        assert_eq!(io.state().coin_counter_pulses(), [2, 1]);
        assert!(!io.write_u8(CPS3_OUTPORT_END_EXCLUSIVE_ADDRESS, 0));
        assert!(!io.write_u16(CPS3_OUTPORT_ADDRESS + 1, [0; 2]));
    }
}
