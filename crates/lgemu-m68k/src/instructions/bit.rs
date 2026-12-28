//! AND/OR/EOR (including the immediate forms), NOT, TAS, and the
//! BTST/BCHG/BCLR/BSET bit instructions.

use crate::effective_address::{Ea, Location, Size};
use crate::flags::{ZERO, logic_ccr};
use crate::opcode_table::{Instruction, Op};
use crate::{Cpu68000Lite, M68kBus};

impl Cpu68000Lite {
    pub(crate) fn execute_bit<M: M68kBus>(
        &mut self,
        instruction: Instruction,
        memory: &mut M,
    ) -> Result<(), String> {
        let Instruction {
            op, size, src, dst, ..
        } = instruction;
        match op {
            Op::And | Op::Or | Op::Eor => {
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
            Op::Not => {
                let location = self.locate_for_read(dst, size, memory)?;
                let result = !self.read_location(location, size, memory)?;
                self.write_location(location, size, result, memory)?;
                self.complete(dst, size);
                self.set_ccr(logic_ccr(self.ccr(), size, result));
                if size == Size::Long && matches!(location, Location::DataRegister(_)) {
                    self.idle(2);
                }
            }
            Op::Tas => {
                let location = self.locate_for_read(dst, Size::Byte, memory)?;
                let value = self.read_location(location, Size::Byte, memory)?;
                if !matches!(location, Location::DataRegister(_)) {
                    self.idle(2);
                }
                self.write_location(location, Size::Byte, value | 0x80, memory)?;
                self.complete(dst, Size::Byte);
                self.set_ccr(logic_ccr(self.ccr(), Size::Byte, value));
            }
            Op::Btst | Op::Bchg | Op::Bclr | Op::Bset => {
                self.bit_operation(op, size, src, dst, memory)?
            }
            _ => unreachable!("{op:?} is not a logic or bit instruction"),
        }
        Ok(())
    }

    /// Tests one bit into Z and optionally changes it. The bit number is
    /// taken modulo 32 for a data register and modulo 8 for a memory byte.
    fn bit_operation<M: M68kBus>(
        &mut self,
        op: Op,
        size: Size,
        src: Ea,
        dst: Ea,
        memory: &mut M,
    ) -> Result<(), String> {
        let number = match src {
            Ea::DataRegister(reg) => self.d[usize::from(reg)],
            _ => u32::from(self.fetch_extension_word(memory)?),
        };
        let index = number & (size.bits() - 1);
        let mask = 1u32 << index;
        let location = self.locate_for_read(dst, size, memory)?;
        let value = self.read_location(location, size, memory)?;
        let zero = if value & mask == 0 { ZERO } else { 0 };
        let register = matches!(location, Location::DataRegister(_));
        let result = match op {
            Op::Btst => {
                self.complete(dst, size);
                self.set_ccr((self.ccr() & !ZERO) | zero);
                if register || (dst == Ea::Immediate && size == Size::Byte) {
                    self.idle(2);
                }
                return Ok(());
            }
            Op::Bchg => value ^ mask,
            Op::Bclr => value & !mask,
            _ => value | mask,
        };
        self.write_location(location, size, result, memory)?;
        self.complete(dst, size);
        self.set_ccr((self.ccr() & !ZERO) | zero);
        if register {
            let low = index < 16;
            self.idle(match (op, low) {
                (Op::Bclr, true) => 4,
                (Op::Bclr, false) => 6,
                (_, true) => 2,
                (_, false) => 4,
            });
        }
        Ok(())
    }
}
