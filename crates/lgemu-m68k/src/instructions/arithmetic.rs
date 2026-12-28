//! Integer and BCD arithmetic: ADD/SUB/CMP families, NEG/NEGX, TST,
//! MULU/MULS, DIVU/DIVS, ABCD/SBCD/NBCD.
//!
//! Flag and timing behaviour, including the undocumented DIVx overflow and
//! BCD V/N results, is ported from ares' `instructions.cpp` (ISC license,
//! Copyright ares team, Near et al).

use crate::effective_address::{Ea, Location, Size};
use crate::flags::{self, CARRY, EXTEND, NEGATIVE, OVERFLOW, ZERO, logic_ccr};
use crate::opcode_table::{Instruction, Op};
use crate::{Cpu68000Lite, M68kBus};

const DIVIDE_BY_ZERO_VECTOR: u32 = 5;

impl Cpu68000Lite {
    pub(crate) fn execute_arithmetic<M: M68kBus>(
        &mut self,
        instruction: Instruction,
        memory: &mut M,
    ) -> Result<(), String> {
        let Instruction {
            op,
            size,
            src,
            dst,
            data,
            ..
        } = instruction;
        match op {
            Op::Add | Op::Sub | Op::Cmp => {
                let source = self.read_ea(src, size, memory)?;
                self.combine(
                    op,
                    size,
                    source,
                    src.is_register_or_immediate(),
                    dst,
                    memory,
                )?;
            }
            Op::Addq | Op::Subq => {
                let source = u32::from(data);
                if let Ea::AddressRegister(reg) = dst {
                    // Address arithmetic always uses 32 bits and keeps the CCR.
                    let an = usize::from(reg);
                    self.a[an] = if op == Op::Addq {
                        self.a[an].wrapping_add(source)
                    } else {
                        self.a[an].wrapping_sub(source)
                    };
                    self.idle(4);
                } else {
                    let op = if op == Op::Addq { Op::Add } else { Op::Sub };
                    self.combine(op, size, source, true, dst, memory)?;
                }
            }
            Op::Adda | Op::Suba | Op::Cmpa => {
                let source = size.sign_extend(self.read_ea(src, size, memory)?);
                let Ea::AddressRegister(reg) = dst else {
                    unreachable!("{op:?} destination {dst:?}");
                };
                let an = usize::from(reg);
                let target = self.a[an];
                match op {
                    Op::Cmpa => {
                        self.set_ccr(flags::compare(self.ccr(), Size::Long, source, target));
                        self.idle(2);
                    }
                    _ => {
                        self.a[an] = if op == Op::Adda {
                            target.wrapping_add(source)
                        } else {
                            target.wrapping_sub(source)
                        };
                        let fast = size != Size::Long || src.is_register_or_immediate();
                        self.idle(if fast { 4 } else { 2 });
                    }
                }
            }
            Op::Addx | Op::Subx => {
                let source = self.read_ea(src, size, memory)?;
                // The destination -(Ax) read has no extra internal cycles.
                let location = self.locate(dst, size, memory)?;
                let target = self.read_location(location, size, memory)?;
                let (result, ccr) = if op == Op::Addx {
                    flags::add(self.ccr(), size, source, target, true)
                } else {
                    flags::sub(self.ccr(), size, source, target, true)
                };
                self.write_location(location, size, result, memory)?;
                self.set_ccr(ccr);
                if size == Size::Long && matches!(dst, Ea::DataRegister(_)) {
                    self.idle(4);
                }
            }
            Op::Cmpm => {
                let source = self.read_ea(src, size, memory)?;
                let target = self.read_ea(dst, size, memory)?;
                self.set_ccr(flags::compare(self.ccr(), size, source, target));
            }
            Op::Neg | Op::Negx => {
                let location = self.locate_for_read(dst, size, memory)?;
                let operand = self.read_location(location, size, memory)?;
                let (result, ccr) = flags::sub(self.ccr(), size, operand, 0, op == Op::Negx);
                self.write_location(location, size, result, memory)?;
                self.complete(dst, size);
                self.set_ccr(ccr);
                if size == Size::Long && matches!(location, Location::DataRegister(_)) {
                    self.idle(2);
                }
            }
            Op::Tst => {
                let value = self.read_ea(dst, size, memory)?;
                self.set_ccr(logic_ccr(self.ccr(), size, value));
            }
            Op::Mulu | Op::Muls => {
                let source = self.read_ea(src, Size::Word, memory)?;
                let dn = dst.data_register();
                let target = self.d[dn] & 0xffff;
                let (result, transitions) = if op == Op::Mulu {
                    (source * target, source.count_ones())
                } else {
                    let product = i32::from(source as u16 as i16) * i32::from(target as u16 as i16);
                    (
                        product as u32,
                        (((source << 1) ^ source) & 0xffff).count_ones(),
                    )
                };
                self.idle(34 + 2 * transitions);
                self.d[dn] = result;
                self.set_ccr(logic_ccr(self.ccr(), Size::Long, result));
            }
            Op::Divu => self.divide_unsigned(src, dst.data_register(), memory)?,
            Op::Divs => self.divide_signed(src, dst.data_register(), memory)?,
            Op::Abcd | Op::Sbcd => {
                let source = self.read_ea(src, Size::Byte, memory)?;
                let location = self.locate(dst, Size::Byte, memory)?;
                let target = self.read_location(location, Size::Byte, memory)?;
                let (result, ccr) = if op == Op::Abcd {
                    decimal_add(self.ccr(), source, target)
                } else {
                    decimal_subtract(self.ccr(), source, target)
                };
                self.write_location(location, Size::Byte, result, memory)?;
                self.set_ccr(ccr);
                if matches!(dst, Ea::DataRegister(_)) {
                    self.idle(2);
                }
            }
            Op::Nbcd => {
                let location = self.locate_for_read(dst, Size::Byte, memory)?;
                let source = self.read_location(location, Size::Byte, memory)?;
                let (result, ccr) = decimal_subtract(self.ccr(), source, 0);
                self.write_location(location, Size::Byte, result, memory)?;
                self.complete(dst, Size::Byte);
                self.set_ccr(ccr);
                if matches!(location, Location::DataRegister(_)) {
                    self.idle(2);
                }
            }
            _ => unreachable!("{op:?} is not an arithmetic instruction"),
        }
        Ok(())
    }

    /// Read-modify-write of `dst` with an already fetched source operand.
    ///
    /// `fast_source` marks a register or immediate source, which makes a
    /// longword register destination two cycles slower than a memory source.
    pub(crate) fn combine<M: M68kBus>(
        &mut self,
        op: Op,
        size: Size,
        source: u32,
        fast_source: bool,
        dst: Ea,
        memory: &mut M,
    ) -> Result<(), String> {
        let location = self.locate_for_read(dst, size, memory)?;
        let target = self.read_location(location, size, memory)?;
        let ccr = self.ccr();
        let register_long = size == Size::Long && matches!(location, Location::DataRegister(_));
        if op == Op::Cmp {
            self.complete(dst, size);
            self.set_ccr(flags::compare(ccr, size, source, target));
            if register_long {
                self.idle(2);
            }
            return Ok(());
        }
        let (result, ccr) = match op {
            Op::Add => flags::add(ccr, size, source, target, false),
            Op::Sub => flags::sub(ccr, size, source, target, false),
            Op::And => (target & source, logic_ccr(ccr, size, target & source)),
            Op::Or => (target | source, logic_ccr(ccr, size, target | source)),
            Op::Eor => (target ^ source, logic_ccr(ccr, size, target ^ source)),
            _ => unreachable!("{op:?} is not a two-operand instruction"),
        };
        self.write_location(location, size, result, memory)?;
        self.complete(dst, size);
        self.set_ccr(ccr);
        if register_long {
            self.idle(if fast_source { 4 } else { 2 });
        }
        Ok(())
    }

    fn divide_unsigned<M: M68kBus>(
        &mut self,
        src: Ea,
        dn: usize,
        memory: &mut M,
    ) -> Result<(), String> {
        let mut dividend = self.d[dn];
        let divisor = self.read_ea(src, Size::Word, memory)? << 16;
        if divisor == 0 {
            self.idle(4);
            return self.take_exception(memory, DIVIDE_BY_ZERO_VECTOR, None);
        }
        let x = self.ccr() & EXTEND;
        if dividend >= divisor {
            self.idle(6);
            self.set_ccr(x | NEGATIVE | OVERFLOW);
            return Ok(());
        }

        let mut ticks = 6;
        let mut quotient: u16 = 0;
        let mut force = dividend >> 31 != 0;
        dividend <<= 1;
        for _ in 0..15 {
            let carry = force || dividend >= divisor;
            if carry {
                dividend = dividend.wrapping_sub(divisor);
            }
            ticks += if !carry {
                8
            } else if !force {
                6
            } else {
                4
            };
            force = dividend >> 31 != 0;
            dividend <<= 1;
            quotient = quotient << 1 | u16::from(carry);
        }
        let carry = force || dividend >= divisor;
        if carry {
            dividend = dividend.wrapping_sub(divisor);
        }
        quotient = quotient << 1 | u16::from(carry);

        self.idle(ticks + 6);
        self.d[dn] = (dividend & 0xffff_0000) | u32::from(quotient);
        self.set_ccr(logic_ccr(x, Size::Word, u32::from(quotient)));
        Ok(())
    }

    fn divide_signed<M: M68kBus>(
        &mut self,
        src: Ea,
        dn: usize,
        memory: &mut M,
    ) -> Result<(), String> {
        let original_dividend = self.d[dn];
        let original_divisor = self.read_ea(src, Size::Word, memory)? << 16;
        if original_divisor == 0 {
            self.idle(4);
            return self.take_exception(memory, DIVIDE_BY_ZERO_VECTOR, None);
        }
        let x = self.ccr() & EXTEND;
        let divisor_negative = original_divisor >> 31 != 0;
        let dividend_negative = original_dividend >> 31 != 0;
        let divisor = if divisor_negative {
            original_divisor.wrapping_neg()
        } else {
            original_divisor
        };
        let mut dividend = original_dividend;
        if dividend_negative {
            dividend = dividend.wrapping_neg();
            self.idle(2);
        }
        if dividend >= divisor {
            self.idle(12);
            self.set_ccr(x | NEGATIVE | OVERFLOW);
            return Ok(());
        }

        let mut quotient: u16 = 0;
        let mut carry = false;
        let mut ticks = 12 + 8;
        for _ in 0..15 {
            dividend <<= 1;
            quotient = quotient << 1 | u16::from(carry);
            carry = dividend >= divisor;
            if carry {
                dividend = dividend.wrapping_sub(divisor);
            }
            ticks += if !carry { 8 } else { 6 };
        }
        quotient = quotient << 1 | u16::from(carry);
        dividend <<= 1;
        carry = dividend >= divisor;
        if carry {
            dividend = dividend.wrapping_sub(divisor);
        }
        quotient = quotient << 1 | u16::from(carry);
        ticks += 4;

        let overflow = if divisor_negative {
            ticks += 4;
            if dividend_negative {
                dividend = dividend.wrapping_neg();
                quotient >> 15 != 0
            } else {
                quotient = quotient.wrapping_neg();
                quotient != 0 && quotient >> 15 == 0
            }
        } else if dividend_negative {
            ticks += 6;
            quotient = quotient.wrapping_neg();
            dividend = dividend.wrapping_neg();
            quotient != 0 && quotient >> 15 == 0
        } else {
            ticks += 2;
            quotient >> 15 != 0
        };

        self.idle(ticks);
        if overflow {
            self.set_ccr(x | NEGATIVE | OVERFLOW);
            return Ok(());
        }
        self.d[dn] = (dividend & 0xffff_0000) | u32::from(quotient);
        self.set_ccr(logic_ccr(x, Size::Word, u32::from(quotient)));
        Ok(())
    }
}

/// ABCD: `target + source + X` in packed BCD.
fn decimal_add(ccr: u16, source: u32, target: u32) -> (u32, u16) {
    let mut result = source + target + u32::from(ccr & EXTEND != 0);
    let mut carry = false;
    let mut overflow = false;
    if (target ^ source ^ result) & 0x10 != 0 || result & 0x0f >= 0x0a {
        let previous = result;
        result += 0x06;
        overflow |= !previous & result & 0x80 != 0;
    }
    if result >= 0xa0 {
        let previous = result;
        result += 0x60;
        carry = true;
        overflow |= !previous & result & 0x80 != 0;
    }
    (result & 0xff, decimal_ccr(ccr, result, carry, overflow))
}

/// SBCD and NBCD: `target - source - X` in packed BCD.
fn decimal_subtract(ccr: u16, source: u32, target: u32) -> (u32, u16) {
    let mut result = target
        .wrapping_sub(source)
        .wrapping_sub(u32::from(ccr & EXTEND != 0));
    let mut carry = false;
    let mut overflow = false;
    let adjust_low = (target ^ source ^ result) & 0x10 != 0;
    let adjust_high = result & 0x100 != 0;
    if adjust_low {
        let previous = result;
        result = result.wrapping_sub(0x06);
        carry = !previous & result & 0x80 != 0;
        overflow |= previous & !result & 0x80 != 0;
    }
    if adjust_high {
        let previous = result;
        result = result.wrapping_sub(0x60);
        carry = true;
        overflow |= previous & !result & 0x80 != 0;
    }
    (result & 0xff, decimal_ccr(ccr, result, carry, overflow))
}

/// BCD results clear Z only when non-zero and copy C into X.
fn decimal_ccr(ccr: u16, result: u32, carry: bool, overflow: bool) -> u16 {
    let mut flags = ccr & ZERO;
    if result & 0xff != 0 {
        flags = 0;
    }
    if carry {
        flags |= CARRY | EXTEND;
    }
    if overflow {
        flags |= OVERFLOW;
    }
    if result & 0x80 != 0 {
        flags |= NEGATIVE;
    }
    flags
}
