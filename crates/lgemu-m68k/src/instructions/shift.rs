//! ASL/ASR/LSL/LSR/ROXL/ROXR/ROL/ROR in their immediate-count,
//! register-count, and one-bit memory forms. The per-bit algorithms follow
//! ares' `algorithms.cpp` (ISC license, Copyright ares team, Near et al).

use crate::effective_address::{Ea, Size};
use crate::flags::{CARRY, EXTEND, NEGATIVE, OVERFLOW, ZERO};
use crate::opcode_table::{Instruction, Op};
use crate::{Cpu68000Lite, M68kBus};

impl Cpu68000Lite {
    pub(crate) fn execute_shift<M: M68kBus>(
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
        if let Ea::DataRegister(reg) = dst {
            let count = match src {
                Ea::DataRegister(count) => self.d[usize::from(count)] & 63,
                _ => u32::from(data),
            };
            let dn = usize::from(reg);
            let (result, ccr) = shift(op, size, size.clip(self.d[dn]), count, self.ccr());
            self.idle(if size == Size::Long { 4 } else { 2 } + 2 * count);
            self.d[dn] = (self.d[dn] & !size.mask()) | result;
            self.set_ccr(ccr);
        } else {
            let location = self.locate_for_read(dst, Size::Word, memory)?;
            let value = self.read_location(location, Size::Word, memory)?;
            let (result, ccr) = shift(op, Size::Word, value, 1, self.ccr());
            self.write_location(location, Size::Word, result, memory)?;
            self.complete(dst, Size::Word);
            self.set_ccr(ccr);
        }
        Ok(())
    }
}

/// Shifts `value` (already clipped to `size`) by `count` bits one bit at a
/// time, returning the clipped result and the new condition codes.
fn shift(op: Op, size: Size, value: u32, count: u32, ccr: u16) -> (u32, u16) {
    let msb = size.msb();
    let mut result = value;
    let mut carry = matches!(op, Op::Roxl | Op::Roxr) && ccr & EXTEND != 0;
    let mut overflow = 0u32;
    for _ in 0..count {
        match op {
            Op::Asl | Op::Lsl => {
                carry = result & msb != 0;
                let before = result;
                result <<= 1;
                overflow |= before ^ result;
            }
            Op::Asr => {
                carry = result & 1 != 0;
                result = result >> 1 | (result & msb);
            }
            Op::Lsr => {
                carry = result & 1 != 0;
                result >>= 1;
            }
            Op::Rol => {
                carry = result & msb != 0;
                result = result << 1 | u32::from(carry);
            }
            Op::Ror => {
                carry = result & 1 != 0;
                result = result >> 1 | if carry { msb } else { 0 };
            }
            Op::Roxl => {
                let extend = carry;
                carry = result & msb != 0;
                result = result << 1 | u32::from(extend);
            }
            Op::Roxr => {
                let extend = carry;
                carry = result & 1 != 0;
                result = result >> 1 | if extend { msb } else { 0 };
            }
            _ => unreachable!("{op:?} is not a shift"),
        }
        result = size.clip(result);
    }

    let mut flags = ccr & EXTEND;
    let updates_extend = match op {
        Op::Roxl | Op::Roxr => true,
        Op::Rol | Op::Ror => false,
        _ => count != 0,
    };
    if updates_extend {
        flags = if carry { EXTEND } else { 0 };
    }
    if carry {
        flags |= CARRY;
    }
    if op == Op::Asl && overflow & msb != 0 {
        flags |= OVERFLOW;
    }
    if result == 0 {
        flags |= ZERO;
    }
    if result & msb != 0 {
        flags |= NEGATIVE;
    }
    (result, flags)
}
