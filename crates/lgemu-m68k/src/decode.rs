use crate::opcode_table::{Family, Instruction, opcode_table};
use crate::{Cpu68000Lite, M68kBus};

impl Cpu68000Lite {
    /// Executes the instruction whose opcode word was just fetched from
    /// `self.pc - 2`.
    ///
    /// Every opcode word decodes to an instruction or to the exception the
    /// MC68000 takes for it, so an `Err` here only ever reports a failed bus
    /// transaction or a failed exception delivery.
    pub(crate) fn execute<M: M68kBus>(
        &mut self,
        opcode: u16,
        memory: &mut M,
    ) -> Result<(), String> {
        let instruction = decode_opcode(opcode);
        match instruction.op.family() {
            Family::DataMove => self.execute_data_move(instruction, memory),
            Family::Arithmetic => self.execute_arithmetic(instruction, memory),
            Family::Bit => self.execute_bit(instruction, memory),
            Family::Shift => self.execute_shift(instruction, memory),
            Family::Branch => self.execute_branch(instruction, memory),
            Family::System => self.execute_system(instruction, memory),
        }
    }
}

/// Looks up one opcode word in the precomputed 65,536-entry table.
#[inline]
pub(crate) fn decode_opcode(opcode: u16) -> Instruction {
    opcode_table()[usize::from(opcode)]
}
