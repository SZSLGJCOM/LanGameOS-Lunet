use crate::{bus::Z80Bus, cpu::Z80Cpu, error::Z80Error};

impl Z80Cpu {
    pub(crate) fn execute_cb<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        _instruction_pc: u16,
        opcode: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        let operation = opcode >> 6;
        let bit_or_shift = (opcode >> 3) & 7;
        let register = opcode & 7;
        let value = self.read_register(bus, register)?;

        match operation {
            0 => {
                let result = self.rotate_shift(bit_or_shift, value);
                self.write_register(bus, register, result)?;
                Ok(if register == 6 { 15 } else { 8 })
            }
            1 => {
                self.bit_test(bit_or_shift, value);
                Ok(if register == 6 { 12 } else { 8 })
            }
            2 => {
                self.write_register(bus, register, value & !(1 << bit_or_shift))?;
                Ok(if register == 6 { 15 } else { 8 })
            }
            _ => {
                self.write_register(bus, register, value | (1 << bit_or_shift))?;
                Ok(if register == 6 { 15 } else { 8 })
            }
        }
    }
}
