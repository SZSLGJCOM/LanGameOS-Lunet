use crate::{
    bus::Z80Bus,
    cpu::Z80Cpu,
    error::{Z80Error, Z80Prefix},
};

impl Z80Cpu {
    pub(crate) fn execute_index_prefix<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        instruction_pc: u16,
        ix: bool,
    ) -> Result<(Z80Prefix, u8, u16), Z80Error<B::Error>> {
        let prefix = if ix { Z80Prefix::Dd } else { Z80Prefix::Fd };
        let opcode = self.fetch_opcode(bus)?;
        if opcode == 0xCB {
            let displacement = self.fetch_byte(bus)?;
            // In the four-byte indexed form, the final byte is an operand
            // read rather than another M1 opcode-fetch cycle.
            let indexed_opcode = self.fetch_byte(bus)?;
            let t_states =
                self.execute_indexed_cb(bus, instruction_pc, ix, displacement, indexed_opcode)?;
            return Ok((
                if ix { Z80Prefix::DdCb } else { Z80Prefix::FdCb },
                indexed_opcode,
                t_states,
            ));
        }

        if matches!(opcode, 0xDD | 0xED | 0xFD) {
            // A prefix followed by another prefix acts as a 4 T-state NOP; the
            // following prefix starts the next instruction.
            self.state_mut().pc = self.state().pc.wrapping_sub(1);
            return Ok((prefix, opcode, 4));
        }
        let t_states = self.execute_indexed(bus, instruction_pc, ix, opcode)?;
        Ok((prefix, opcode, t_states))
    }

    fn execute_indexed<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        instruction_pc: u16,
        ix: bool,
        opcode: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        match opcode {
            0x09 | 0x19 | 0x29 | 0x39 => {
                let pair = (opcode >> 4) & 3;
                let left = self.index(ix);
                let right = if pair == 2 { left } else { self.pair(pair) };
                let result = self.add16(left, right);
                self.set_index(ix, result);
                Ok(15)
            }
            0x21 => {
                let value = self.fetch_u16(bus)?;
                self.set_index(ix, value);
                Ok(14)
            }
            0x22 => {
                let address = self.fetch_u16(bus)?;
                self.write_u16(bus, address, self.index(ix))?;
                Ok(20)
            }
            0x23 => {
                self.set_index(ix, self.index(ix).wrapping_add(1));
                Ok(10)
            }
            0x2A => {
                let address = self.fetch_u16(bus)?;
                let value = self.read_u16(bus, address)?;
                self.set_index(ix, value);
                Ok(20)
            }
            0x2B => {
                self.set_index(ix, self.index(ix).wrapping_sub(1));
                Ok(10)
            }
            0x34 | 0x35 => {
                let address = self.fetch_index_address(bus, ix)?;
                let value = self.read_memory(bus, address)?;
                let result = if opcode == 0x34 {
                    self.increment8(value)
                } else {
                    self.decrement8(value)
                };
                self.write_memory(bus, address, result)?;
                Ok(23)
            }
            0x36 => {
                let address = self.fetch_index_address(bus, ix)?;
                let value = self.fetch_byte(bus)?;
                self.write_memory(bus, address, value)?;
                Ok(19)
            }
            0x46 | 0x4E | 0x56 | 0x5E | 0x66 | 0x6E | 0x7E => {
                let register = (opcode >> 3) & 7;
                let address = self.fetch_index_address(bus, ix)?;
                let value = self.read_memory(bus, address)?;
                self.write_register(bus, register, value)?;
                Ok(19)
            }
            0x70..=0x77 if opcode != 0x76 => {
                let register = opcode & 7;
                let value = self.read_register(bus, register)?;
                let address = self.fetch_index_address(bus, ix)?;
                self.write_memory(bus, address, value)?;
                Ok(19)
            }
            0x86 | 0x8E | 0x96 | 0x9E | 0xA6 | 0xAE | 0xB6 | 0xBE => {
                let operation = (opcode >> 3) & 7;
                let address = self.fetch_index_address(bus, ix)?;
                let value = self.read_memory(bus, address)?;
                self.execute_alu(operation, value);
                Ok(19)
            }
            0xE1 => {
                let value = self.pop_u16(bus)?;
                self.set_index(ix, value);
                Ok(14)
            }
            0xE3 => {
                let stack = self.read_u16(bus, self.state().sp)?;
                let index = self.index(ix);
                self.write_u16(bus, self.state().sp, index)?;
                self.set_index(ix, stack);
                Ok(23)
            }
            0xE5 => {
                self.push_u16(bus, self.index(ix))?;
                Ok(15)
            }
            0xE9 => {
                self.state_mut().pc = self.index(ix);
                Ok(8)
            }
            0xF9 => {
                self.state_mut().sp = self.index(ix);
                Ok(10)
            }
            _ => self.execute_index_fallthrough(bus, instruction_pc, ix, opcode),
        }
    }

    /// DD/FD before an opcode without an indexed form. H/L operands select
    /// the index-register halves (IXH/IXL, IYH/IYL); every other opcode runs
    /// unchanged after the 4 T-state prefix fetch.
    fn execute_index_fallthrough<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        instruction_pc: u16,
        ix: bool,
        opcode: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        if !uses_index_halves(opcode) {
            return Ok(4 + self.execute_base(bus, instruction_pc, opcode)?);
        }
        let hl = self.state().registers.hl();
        let index = self.index(ix);
        self.state_mut().registers.set_hl(index);
        let result = self.execute_base(bus, instruction_pc, opcode);
        let halves = self.state().registers.hl();
        self.state_mut().registers.set_hl(hl);
        self.set_index(ix, halves);
        Ok(4 + result?)
    }

    fn execute_indexed_cb<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        _instruction_pc: u16,
        ix: bool,
        displacement: u8,
        opcode: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        // Encodings with a register field other than 6 also copy the result
        // into that register (undocumented on Zilog parts, used by games).
        let register = opcode & 7;
        let operation = opcode >> 6;
        let bit_or_shift = (opcode >> 3) & 7;
        let address = self.index_address(ix, displacement);
        let value = self.read_memory(bus, address)?;
        match operation {
            0 => {
                let result = self.rotate_shift(bit_or_shift, value);
                self.write_memory(bus, address, result)?;
                self.copy_indexed_result(bus, register, result)?;
                Ok(23)
            }
            1 => {
                self.bit_test(bit_or_shift, value);
                Ok(20)
            }
            2 => {
                let result = value & !(1 << bit_or_shift);
                self.write_memory(bus, address, result)?;
                self.copy_indexed_result(bus, register, result)?;
                Ok(23)
            }
            _ => {
                let result = value | (1 << bit_or_shift);
                self.write_memory(bus, address, result)?;
                self.copy_indexed_result(bus, register, result)?;
                Ok(23)
            }
        }
    }

    fn copy_indexed_result<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        register: u8,
        result: u8,
    ) -> Result<(), Z80Error<B::Error>> {
        if register == 6 {
            return Ok(());
        }
        self.write_register(bus, register, result)
    }

    fn fetch_index_address<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        ix: bool,
    ) -> Result<u16, Z80Error<B::Error>> {
        let displacement = self.fetch_byte(bus)?;
        Ok(self.index_address(ix, displacement))
    }

    fn index_address(&self, ix: bool, displacement: u8) -> u16 {
        self.index(ix)
            .wrapping_add_signed(i16::from(displacement as i8))
    }

    fn index(&self, ix: bool) -> u16 {
        if ix { self.state().ix } else { self.state().iy }
    }

    fn set_index(&mut self, ix: bool, value: u16) {
        if ix {
            self.state_mut().ix = value;
        } else {
            self.state_mut().iy = value;
        }
    }
}

/// Unprefixed opcodes whose H/L register operands become IXH/IXL (or
/// IYH/IYL) under a DD/FD prefix. Memory forms using (HL) are handled by the
/// indexed (IX+d) table before this is consulted.
fn uses_index_halves(opcode: u8) -> bool {
    let y = (opcode >> 3) & 7;
    let z = opcode & 7;
    match opcode >> 6 {
        0 => matches!(opcode, 0x24 | 0x25 | 0x26 | 0x2C | 0x2D | 0x2E),
        1 => (matches!(y, 4 | 5) || matches!(z, 4 | 5)) && y != 6 && z != 6,
        2 => matches!(z, 4 | 5),
        _ => false,
    }
}
