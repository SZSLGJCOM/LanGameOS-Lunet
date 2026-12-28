use crate::cpu::Z80Cpu;

pub(crate) const FLAG_C: u8 = 0x01;
pub(crate) const FLAG_N: u8 = 0x02;
pub(crate) const FLAG_PV: u8 = 0x04;
pub(crate) const FLAG_X: u8 = 0x08;
pub(crate) const FLAG_H: u8 = 0x10;
pub(crate) const FLAG_Y: u8 = 0x20;
pub(crate) const FLAG_Z: u8 = 0x40;
pub(crate) const FLAG_S: u8 = 0x80;
pub(crate) const FLAG_XY: u8 = FLAG_X | FLAG_Y;

pub(crate) fn parity(value: u8) -> bool {
    value.count_ones().is_multiple_of(2)
}

pub(crate) fn szp_flags(value: u8) -> u8 {
    (value & (FLAG_S | FLAG_XY))
        | if value == 0 { FLAG_Z } else { 0 }
        | if parity(value) { FLAG_PV } else { 0 }
}

impl Z80Cpu {
    pub(crate) fn condition(&self, code: u8) -> bool {
        let flags = self.state().registers.f;
        match code & 7 {
            0 => flags & FLAG_Z == 0,
            1 => flags & FLAG_Z != 0,
            2 => flags & FLAG_C == 0,
            3 => flags & FLAG_C != 0,
            4 => flags & FLAG_PV == 0,
            5 => flags & FLAG_PV != 0,
            6 => flags & FLAG_S == 0,
            _ => flags & FLAG_S != 0,
        }
    }

    pub(crate) fn add_a(&mut self, value: u8, with_carry: bool) {
        let a = self.state().registers.a;
        let carry = u8::from(with_carry && self.state().registers.f & FLAG_C != 0);
        let wide = u16::from(a) + u16::from(value) + u16::from(carry);
        let result = wide as u8;
        let overflow = (!(a ^ value) & (a ^ result) & 0x80) != 0;
        self.state_mut().registers.a = result;
        self.state_mut().registers.f = (result & (FLAG_S | FLAG_XY))
            | if result == 0 { FLAG_Z } else { 0 }
            | if (a & 0x0F) + (value & 0x0F) + carry > 0x0F {
                FLAG_H
            } else {
                0
            }
            | if overflow { FLAG_PV } else { 0 }
            | if wide > 0xFF { FLAG_C } else { 0 };
    }

    pub(crate) fn sub_a(&mut self, value: u8, with_carry: bool, store: bool) {
        let a = self.state().registers.a;
        let carry = u8::from(with_carry && self.state().registers.f & FLAG_C != 0);
        let result = a.wrapping_sub(value).wrapping_sub(carry);
        let borrow = u16::from(a) < u16::from(value) + u16::from(carry);
        let half_borrow = (a & 0x0F) < (value & 0x0F).wrapping_add(carry);
        let overflow = ((a ^ value) & (a ^ result) & 0x80) != 0;
        if store {
            self.state_mut().registers.a = result;
        }
        self.state_mut().registers.f = (result & (FLAG_S | FLAG_XY))
            | if result == 0 { FLAG_Z } else { 0 }
            | if half_borrow { FLAG_H } else { 0 }
            | if overflow { FLAG_PV } else { 0 }
            | FLAG_N
            | if borrow { FLAG_C } else { 0 };
    }

    pub(crate) fn and_a(&mut self, value: u8) {
        let result = self.state().registers.a & value;
        self.state_mut().registers.a = result;
        self.state_mut().registers.f = szp_flags(result) | FLAG_H;
    }

    pub(crate) fn xor_a(&mut self, value: u8) {
        let result = self.state().registers.a ^ value;
        self.state_mut().registers.a = result;
        self.state_mut().registers.f = szp_flags(result);
    }

    pub(crate) fn or_a(&mut self, value: u8) {
        let result = self.state().registers.a | value;
        self.state_mut().registers.a = result;
        self.state_mut().registers.f = szp_flags(result);
    }

    pub(crate) fn execute_alu(&mut self, operation: u8, value: u8) {
        match operation & 7 {
            0 => self.add_a(value, false),
            1 => self.add_a(value, true),
            2 => self.sub_a(value, false, true),
            3 => self.sub_a(value, true, true),
            4 => self.and_a(value),
            5 => self.xor_a(value),
            6 => self.or_a(value),
            _ => self.sub_a(value, false, false),
        }
    }

    pub(crate) fn increment8(&mut self, value: u8) -> u8 {
        let result = value.wrapping_add(1);
        let carry = self.state().registers.f & FLAG_C;
        self.state_mut().registers.f = carry
            | (result & (FLAG_S | FLAG_XY))
            | if result == 0 { FLAG_Z } else { 0 }
            | if value & 0x0F == 0x0F { FLAG_H } else { 0 }
            | if value == 0x7F { FLAG_PV } else { 0 };
        result
    }

    pub(crate) fn decrement8(&mut self, value: u8) -> u8 {
        let result = value.wrapping_sub(1);
        let carry = self.state().registers.f & FLAG_C;
        self.state_mut().registers.f = carry
            | (result & (FLAG_S | FLAG_XY))
            | if result == 0 { FLAG_Z } else { 0 }
            | if value & 0x0F == 0 { FLAG_H } else { 0 }
            | if value == 0x80 { FLAG_PV } else { 0 }
            | FLAG_N;
        result
    }

    pub(crate) fn add16(&mut self, left: u16, right: u16) -> u16 {
        let result = left.wrapping_add(right);
        let preserved = self.state().registers.f & (FLAG_S | FLAG_Z | FLAG_PV);
        self.state_mut().registers.f = preserved
            | ((result >> 8) as u8 & FLAG_XY)
            | if (left & 0x0FFF) + (right & 0x0FFF) > 0x0FFF {
                FLAG_H
            } else {
                0
            }
            | if u32::from(left) + u32::from(right) > 0xFFFF {
                FLAG_C
            } else {
                0
            };
        result
    }

    pub(crate) fn adc16(&mut self, left: u16, right: u16, subtract: bool) -> u16 {
        let carry = u16::from(self.state().registers.f & FLAG_C != 0);
        let (result, half, overflow, carry_out) = if subtract {
            let result = left.wrapping_sub(right).wrapping_sub(carry);
            (
                result,
                (left & 0x0FFF) < (right & 0x0FFF) + carry,
                ((left ^ right) & (left ^ result) & 0x8000) != 0,
                u32::from(left) < u32::from(right) + u32::from(carry),
            )
        } else {
            let result = left.wrapping_add(right).wrapping_add(carry);
            (
                result,
                (left & 0x0FFF) + (right & 0x0FFF) + carry > 0x0FFF,
                (!(left ^ right) & (left ^ result) & 0x8000) != 0,
                u32::from(left) + u32::from(right) + u32::from(carry) > 0xFFFF,
            )
        };
        self.state_mut().registers.f = ((result >> 8) as u8 & (FLAG_S | FLAG_XY))
            | if result == 0 { FLAG_Z } else { 0 }
            | if half { FLAG_H } else { 0 }
            | if overflow { FLAG_PV } else { 0 }
            | if subtract { FLAG_N } else { 0 }
            | if carry_out { FLAG_C } else { 0 };
        result
    }

    pub(crate) fn daa(&mut self) {
        let old_a = self.state().registers.a;
        let old_f = self.state().registers.f;
        let subtract = old_f & FLAG_N != 0;
        let mut correction = 0;
        let mut carry = old_f & FLAG_C != 0;
        if old_f & FLAG_H != 0 || (!subtract && old_a & 0x0F > 9) {
            correction |= 0x06;
        }
        if carry || (!subtract && old_a > 0x99) {
            correction |= 0x60;
            carry = true;
        }
        let result = if subtract {
            old_a.wrapping_sub(correction)
        } else {
            old_a.wrapping_add(correction)
        };
        self.state_mut().registers.a = result;
        self.state_mut().registers.f = szp_flags(result)
            | (old_f & FLAG_N)
            | if (old_a ^ result) & 0x10 != 0 {
                FLAG_H
            } else {
                0
            }
            | if carry { FLAG_C } else { 0 };
    }

    pub(crate) fn rotate_accumulator(&mut self, operation: u8) {
        let value = self.state().registers.a;
        let old_carry = u8::from(self.state().registers.f & FLAG_C != 0);
        let (result, carry) = match operation & 3 {
            0 => (value.rotate_left(1), value >> 7),
            1 => (value.rotate_right(1), value & 1),
            2 => ((value << 1) | old_carry, value >> 7),
            _ => ((value >> 1) | (old_carry << 7), value & 1),
        };
        let preserved = self.state().registers.f & (FLAG_S | FLAG_Z | FLAG_PV);
        self.state_mut().registers.a = result;
        self.state_mut().registers.f =
            preserved | (result & FLAG_XY) | if carry != 0 { FLAG_C } else { 0 };
    }

    /// CB-group rotate/shift. Operation 6 is the undocumented SLL (shift left,
    /// bit 0 set).
    pub(crate) fn rotate_shift(&mut self, operation: u8, value: u8) -> u8 {
        let old_carry = u8::from(self.state().registers.f & FLAG_C != 0);
        let (result, carry) = match operation & 7 {
            0 => (value.rotate_left(1), value >> 7),
            1 => (value.rotate_right(1), value & 1),
            2 => ((value << 1) | old_carry, value >> 7),
            3 => ((value >> 1) | (old_carry << 7), value & 1),
            4 => (value << 1, value >> 7),
            5 => ((value >> 1) | (value & 0x80), value & 1),
            6 => ((value << 1) | 1, value >> 7),
            _ => (value >> 1, value & 1),
        };
        self.state_mut().registers.f = szp_flags(result) | if carry != 0 { FLAG_C } else { 0 };
        result
    }

    pub(crate) fn bit_test(&mut self, bit: u8, value: u8) {
        let clear = value & (1 << bit) == 0;
        let carry = self.state().registers.f & FLAG_C;
        self.state_mut().registers.f = carry
            | FLAG_H
            | (value & FLAG_XY)
            | if clear { FLAG_Z | FLAG_PV } else { 0 }
            | if bit == 7 && !clear { FLAG_S } else { 0 };
    }
}
