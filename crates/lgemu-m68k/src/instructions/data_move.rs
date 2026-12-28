//! MOVE, MOVEA, MOVEQ, MOVEM, MOVEP, LEA, PEA, EXG, SWAP, EXT, and CLR.

use crate::effective_address::{Ea, Location, Size};
use crate::flags::logic_ccr;
use crate::opcode_table::{Instruction, Op};
use crate::{Cpu68000Lite, M68kBus};

impl Cpu68000Lite {
    pub(crate) fn execute_data_move<M: M68kBus>(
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
            Op::Move => {
                let value = self.read_ea(src, size, memory)?;
                self.write_ea(dst, size, value, memory)?;
                self.set_ccr(logic_ccr(self.ccr(), size, value));
            }
            Op::Movea => {
                let location = self.locate_for_read(src, size, memory)?;
                let value = size.sign_extend(self.read_location(location, size, memory)?);
                self.complete(src, size);
                let an = dst.address_register();
                self.a[an] = value;
                if let (Ea::PcIndex, Size::Long, Location::Memory(address)) = (src, size, location)
                {
                    self.record_pc_relative_long_movea(an, address);
                }
            }
            Op::Moveq => {
                let value = Size::Byte.sign_extend(u32::from(data));
                self.d[dst.data_register()] = value;
                self.set_ccr(logic_ccr(self.ccr(), Size::Long, value));
            }
            Op::MovemToMemory => self.movem_to_memory(size, dst, memory)?,
            Op::MovemToRegisters => self.movem_to_registers(size, src, memory)?,
            Op::MovepToMemory => {
                let address = self.control_address(dst, memory)?;
                let value = self.d[src.data_register()];
                for index in 0..size.bytes() {
                    let shift = size.bits() - 8 * (index + 1);
                    let lane = address.wrapping_add(2 * index);
                    self.write_memory(Size::Byte, lane, value >> shift, memory)?;
                }
            }
            Op::MovepToRegister => {
                let address = self.control_address(src, memory)?;
                let mut value = self.d[dst.data_register()];
                for index in 0..size.bytes() {
                    let shift = size.bits() - 8 * (index + 1);
                    let lane = address.wrapping_add(2 * index);
                    let byte = self.read_memory(Size::Byte, lane, memory)?;
                    value = (value & !(0xff << shift)) | (byte << shift);
                }
                self.d[dst.data_register()] = value;
            }
            Op::Lea => {
                let address = self.control_address(src, memory)?;
                if src.is_index() {
                    self.idle(2);
                }
                self.a[dst.address_register()] = address;
            }
            Op::Pea => {
                let address = self.control_address(src, memory)?;
                if src.is_index() {
                    self.idle(2);
                }
                self.push(Size::Long, address, memory)?;
            }
            Op::Exg => {
                let first = self.register_value(src);
                let second = self.register_value(dst);
                self.set_register_value(src, second);
                self.set_register_value(dst, first);
                self.idle(2);
            }
            Op::Swap => {
                let dn = dst.data_register();
                let value = self.d[dn].rotate_left(16);
                self.d[dn] = value;
                self.set_ccr(logic_ccr(self.ccr(), Size::Long, value));
            }
            Op::Ext => {
                let dn = dst.data_register();
                let (from, to) = match size {
                    Size::Long => (Size::Word, Size::Long),
                    _ => (Size::Byte, Size::Word),
                };
                let value = from.sign_extend(self.d[dn]);
                self.d[dn] = (self.d[dn] & !to.mask()) | to.clip(value);
                self.set_ccr(logic_ccr(self.ccr(), to, value));
            }
            Op::Clr => {
                // The MC68000 reads the operand before clearing it. Only the
                // bus timing of that read is modelled so a write-only device
                // register is not read.
                let location = self.locate_for_read(dst, size, memory)?;
                if let Location::Memory(_) = location {
                    self.idle(if size == Size::Long { 8 } else { 4 });
                }
                self.write_location(location, size, 0, memory)?;
                self.complete(dst, size);
                if size == Size::Long && matches!(location, Location::DataRegister(_)) {
                    self.idle(2);
                }
                self.set_ccr(logic_ccr(self.ccr(), size, 0));
            }
            _ => unreachable!("{op:?} is not a data-movement instruction"),
        }
        Ok(())
    }

    fn register_value(&self, ea: Ea) -> u32 {
        match ea {
            Ea::DataRegister(reg) => self.d[usize::from(reg)],
            _ => self.a[ea.address_register()],
        }
    }

    fn set_register_value(&mut self, ea: Ea, value: u32) {
        match ea {
            Ea::DataRegister(reg) => self.d[usize::from(reg)] = value,
            _ => self.a[ea.address_register()] = value,
        }
    }

    /// MOVEM registers to memory. -(An) stores A7..D0 downwards; the base
    /// register is written back once, after every transfer, so a listed base
    /// register is stored with its initial value.
    fn movem_to_memory<M: M68kBus>(
        &mut self,
        size: Size,
        dst: Ea,
        memory: &mut M,
    ) -> Result<(), String> {
        let list = self.fetch_extension_word(memory)?;
        let mut address = match dst {
            Ea::PreDecrement(reg) => self.a[usize::from(reg)],
            _ => self.control_address(dst, memory)?,
        };
        for bit in 0..16 {
            if list & (1 << bit) == 0 {
                continue;
            }
            let index = if matches!(dst, Ea::PreDecrement(_)) {
                15 - bit
            } else {
                bit
            };
            let value = if index < 8 {
                self.d[index]
            } else {
                self.a[index - 8]
            };
            if matches!(dst, Ea::PreDecrement(_)) {
                address = address.wrapping_sub(size.bytes());
                self.write_memory(size, address, value, memory)?;
            } else {
                self.write_memory(size, address, value, memory)?;
                address = address.wrapping_add(size.bytes());
            }
        }
        if let Ea::PreDecrement(reg) = dst {
            self.a[usize::from(reg)] = address;
        }
        Ok(())
    }

    /// MOVEM memory to registers. Words are sign-extended into the whole
    /// register; (An)+ writes the final address back last.
    fn movem_to_registers<M: M68kBus>(
        &mut self,
        size: Size,
        src: Ea,
        memory: &mut M,
    ) -> Result<(), String> {
        let list = self.fetch_extension_word(memory)?;
        let mut address = match src {
            Ea::PostIncrement(reg) => self.a[usize::from(reg)],
            _ => self.control_address(src, memory)?,
        };
        for index in 0..16 {
            if list & (1 << index) == 0 {
                continue;
            }
            let value = size.sign_extend(self.read_memory(size, address, memory)?);
            if index < 8 {
                self.d[index] = value;
            } else {
                self.a[index - 8] = value;
            }
            address = address.wrapping_add(size.bytes());
        }
        // The MC68000 ends with one extra word read past the last register;
        // only its timing is modelled so it cannot fault an unmapped address.
        self.idle(4);
        if let Ea::PostIncrement(reg) = src {
            self.a[usize::from(reg)] = address;
        }
        Ok(())
    }
}
