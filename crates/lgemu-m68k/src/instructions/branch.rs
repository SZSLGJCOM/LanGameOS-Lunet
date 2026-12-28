//! Bcc/BRA/BSR, DBcc, Scc, JMP/JSR, RTS, and RTR.
//!
//! Internal-cycle counts reproduce ares' prefetch-driven timings with the
//! core's model of one opcode fetch per step plus one read per extension
//! word (ISC license, Copyright ares team, Near et al).

use crate::effective_address::{Ea, Location, Size};
use crate::opcode_table::{Instruction, Op};
use crate::{Cpu68000Lite, M68kBus};

impl Cpu68000Lite {
    pub(crate) fn execute_branch<M: M68kBus>(
        &mut self,
        instruction: Instruction,
        memory: &mut M,
    ) -> Result<(), String> {
        let Instruction {
            op,
            src,
            dst,
            data,
            condition,
            ..
        } = instruction;
        match op {
            Op::Bcc | Op::Bra | Op::Bsr => {
                // Displacements are relative to the address after the opcode.
                let base = self.pc;
                if op == Op::Bcc && !self.condition(condition) {
                    if data == 0 {
                        self.fetch_extension_word(memory)?;
                    }
                    self.idle(4);
                    return Ok(());
                }
                let displacement = if data == 0 {
                    Size::Word.sign_extend(u32::from(self.fetch_extension_word(memory)?))
                } else {
                    self.idle(4);
                    Size::Byte.sign_extend(u32::from(data))
                };
                self.idle(2);
                if op == Op::Bsr {
                    self.push(Size::Long, self.pc, memory)?;
                }
                self.pc = base.wrapping_add(displacement);
            }
            Op::Dbcc => {
                let base = self.pc;
                let displacement =
                    Size::Word.sign_extend(u32::from(self.fetch_extension_word(memory)?));
                if self.condition(condition) {
                    self.idle(4);
                    return Ok(());
                }
                let dn = dst.data_register();
                let counter = self.d[dn].wrapping_sub(1) & 0xffff;
                self.d[dn] = (self.d[dn] & 0xffff_0000) | counter;
                if counter != 0xffff {
                    self.pc = base.wrapping_add(displacement);
                    self.idle(2);
                } else {
                    self.idle(6);
                }
            }
            Op::Scc => {
                let location = self.locate_for_read(dst, Size::Byte, memory)?;
                // The MC68000 reads the destination first; only the timing of
                // that read is modelled so a write-only register is not read.
                if let Location::Memory(_) = location {
                    self.idle(4);
                }
                let set = self.condition(condition);
                self.write_location(location, Size::Byte, if set { 0xff } else { 0 }, memory)?;
                self.complete(dst, Size::Byte);
                if set && matches!(location, Location::DataRegister(_)) {
                    self.idle(2);
                }
            }
            Op::Jmp | Op::Jsr => {
                let target = self.control_address(src, memory)?;
                self.idle(control_transfer_cycles(src));
                if op == Op::Jsr {
                    self.push(Size::Long, self.pc, memory)?;
                }
                self.pc = target;
            }
            Op::Rts => {
                self.pc = self.pop(Size::Long, memory)?;
                self.idle(4);
            }
            Op::Rtr => {
                let ccr = self.pop(Size::Word, memory)?;
                self.pc = self.pop(Size::Long, memory)?;
                self.set_ccr(ccr as u16);
                self.idle(4);
            }
            _ => unreachable!("{op:?} is not a program-control instruction"),
        }
        Ok(())
    }
}

/// Internal cycles JMP/JSR spend beyond their extension-word reads,
/// including the refill of the prefetch queue at the target.
const fn control_transfer_cycles(ea: Ea) -> u32 {
    match ea {
        Ea::Indirect(_) => 4,
        Ea::Displacement(_) | Ea::AbsoluteShort | Ea::PcDisplacement => 2,
        // The brief-extension calculation already accounted for two cycles.
        Ea::Index(_) | Ea::PcIndex => 4,
        _ => 0,
    }
}
