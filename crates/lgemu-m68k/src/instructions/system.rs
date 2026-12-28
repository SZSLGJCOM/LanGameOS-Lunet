//! Status-register and supervisor instructions, traps, CHK, LINK/UNLK,
//! RTE, STOP, RESET, NOP, and the illegal/line-A/line-F exceptions.

use crate::effective_address::{Location, Size};
use crate::flags::{self, NEGATIVE, OVERFLOW};
use crate::opcode_table::{Instruction, Op};
use crate::{Cpu68000Lite, M68kBus};

const CHK_VECTOR: u32 = 6;
const TRAPV_VECTOR: u32 = 7;
const TRAP_BASE_VECTOR: u32 = 32;

impl Cpu68000Lite {
    pub(crate) fn execute_system<M: M68kBus>(
        &mut self,
        instruction: Instruction,
        memory: &mut M,
    ) -> Result<(), String> {
        let Instruction {
            op, src, dst, data, ..
        } = instruction;
        // No extension word has been fetched yet, so this is the address of
        // the opcode: the PC stacked by privilege and illegal exceptions.
        let instruction_pc = self.pc.wrapping_sub(2);
        let privileged = matches!(
            op,
            Op::Rte
                | Op::MoveToUsp
                | Op::MoveFromUsp
                | Op::MoveToSr
                | Op::AndiToSr
                | Op::OriToSr
                | Op::EoriToSr
                | Op::Stop
                | Op::Reset
        );
        if privileged && !self.require_supervisor(memory, instruction_pc)? {
            return Ok(());
        }
        match op {
            Op::Nop => {}
            Op::Illegal => self.take_exception_at(memory, u32::from(data), None, instruction_pc)?,
            Op::Trap => self.take_exception(memory, TRAP_BASE_VECTOR + u32::from(data), None)?,
            Op::Trapv => {
                if self.flag(OVERFLOW) {
                    self.take_exception(memory, TRAPV_VECTOR, None)?;
                }
            }
            Op::Chk => {
                let bound = self.read_ea(src, Size::Word, memory)?;
                let value = self.d[dst.data_register()] & 0xffff;
                let above = flags::compare(self.ccr(), Size::Word, value, bound);
                let out_of_bounds = above & (NEGATIVE | OVERFLOW) != 0;
                self.set_ccr(flags::compare(self.ccr(), Size::Word, 0, value));
                self.idle(4);
                if out_of_bounds {
                    self.take_exception(memory, CHK_VECTOR, None)?;
                } else {
                    self.idle(2);
                    if self.flag(NEGATIVE) {
                        self.take_exception(memory, CHK_VECTOR, None)?;
                    }
                }
            }
            Op::Link => {
                let an = dst.address_register();
                let displacement =
                    Size::Word.sign_extend(u32::from(self.fetch_extension_word(memory)?));
                self.push(Size::Long, self.a[an], memory)?;
                self.a[an] = self.a[7];
                self.a[7] = self.a[7].wrapping_add(displacement);
            }
            Op::Unlk => {
                let an = dst.address_register();
                self.a[7] = self.a[an];
                self.a[an] = self.pop(Size::Long, memory)?;
            }
            Op::Rte => {
                let sr = self.pop(Size::Word, memory)?;
                self.pc = self.pop(Size::Long, memory)?;
                self.set_status_register(sr as u16);
                self.idle(4);
            }
            Op::MoveToUsp => self.set_user_stack_pointer(self.a[src.address_register()]),
            Op::MoveFromUsp => self.a[dst.address_register()] = self.user_stack_pointer(),
            Op::MoveFromSr => {
                let location = self.locate_for_read(dst, Size::Word, memory)?;
                // As for CLR, only the timing of the MC68000's destination
                // read is modelled.
                if let Location::Memory(_) = location {
                    self.idle(4);
                }
                self.write_location(location, Size::Word, u32::from(self.sr), memory)?;
                self.complete(dst, Size::Word);
                if let Location::DataRegister(_) = location {
                    self.idle(2);
                }
            }
            Op::MoveToCcr | Op::MoveToSr => {
                let value = self.read_ea(src, Size::Word, memory)? as u16;
                self.idle(8);
                if op == Op::MoveToCcr {
                    self.set_ccr(value);
                } else {
                    self.set_status_register(value);
                }
            }
            Op::AndiToCcr | Op::OriToCcr | Op::EoriToCcr => {
                let immediate = self.fetch_extension_word(memory)?;
                let ccr = self.ccr();
                self.set_ccr(match op {
                    Op::AndiToCcr => ccr & immediate,
                    Op::OriToCcr => ccr | immediate,
                    _ => ccr ^ immediate,
                });
                self.idle(12);
            }
            Op::AndiToSr | Op::OriToSr | Op::EoriToSr => {
                let immediate = self.fetch_extension_word(memory)?;
                self.set_status_register(match op {
                    Op::AndiToSr => self.sr & immediate,
                    Op::OriToSr => self.sr | immediate,
                    _ => self.sr ^ immediate,
                });
                self.idle(12);
            }
            Op::Stop => {
                // STOP takes four clocks: its immediate word is already in
                // the prefetch queue and a stopped processor does not refill
                // the queue, so the word read adds no bus cycle here.
                let sr = memory.read_instruction16(self.pc)?;
                self.pc = self.pc.wrapping_add(2);
                self.set_status_register(sr);
                memory.set_halt_requested(true);
            }
            // The RESET line pulse (124 clocks) has no board hook yet; the
            // processor itself continues with the next instruction.
            Op::Reset => self.idle(128),
            _ => unreachable!("{op:?} is not a system instruction"),
        }
        Ok(())
    }
}
