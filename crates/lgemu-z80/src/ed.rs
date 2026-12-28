use crate::{
    alu::{FLAG_C, FLAG_H, FLAG_N, FLAG_PV, FLAG_S, FLAG_XY, FLAG_Z, szp_flags},
    bus::Z80Bus,
    cpu::Z80Cpu,
    error::{Z80BusOperation, Z80Error},
    state::InterruptMode,
};

impl Z80Cpu {
    pub(crate) fn execute_ed<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        _instruction_pc: u16,
        opcode: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        match opcode {
            0x40 | 0x48 | 0x50 | 0x58 | 0x60 | 0x68 | 0x78 => {
                let register = (opcode >> 3) & 7;
                let value = self.input_port(bus, self.state().registers.bc())?;
                self.write_register(bus, register, value)?;
                let carry = self.state().registers.f & FLAG_C;
                self.state_mut().registers.f = carry | szp_flags(value);
                Ok(12)
            }
            0x70 => {
                // IN (C): flags only, the value is discarded.
                let value = self.input_port(bus, self.state().registers.bc())?;
                let carry = self.state().registers.f & FLAG_C;
                self.state_mut().registers.f = carry | szp_flags(value);
                Ok(12)
            }
            0x71 => {
                // OUT (C),0 on NMOS parts.
                self.output_port(bus, self.state().registers.bc(), 0)?;
                Ok(12)
            }
            0x41 | 0x49 | 0x51 | 0x59 | 0x61 | 0x69 | 0x79 => {
                let register = (opcode >> 3) & 7;
                let value = self.read_register(bus, register)?;
                self.output_port(bus, self.state().registers.bc(), value)?;
                Ok(12)
            }
            0x42 | 0x52 | 0x62 | 0x72 | 0x4A | 0x5A | 0x6A | 0x7A => {
                let pair = (opcode >> 4) & 3;
                let subtract = opcode & 0x08 == 0;
                let result = self.adc16(self.state().registers.hl(), self.pair(pair), subtract);
                self.state_mut().registers.set_hl(result);
                Ok(15)
            }
            0x43 | 0x53 | 0x63 | 0x73 => {
                let pair = (opcode >> 4) & 3;
                let address = self.fetch_u16(bus)?;
                self.write_u16(bus, address, self.pair(pair))?;
                Ok(20)
            }
            0x4B | 0x5B | 0x6B | 0x7B => {
                let pair = (opcode >> 4) & 3;
                let address = self.fetch_u16(bus)?;
                let value = self.read_u16(bus, address)?;
                self.set_pair(pair, value);
                Ok(20)
            }
            0x44 | 0x4C | 0x54 | 0x5C | 0x64 | 0x6C | 0x74 | 0x7C => {
                let value = self.state().registers.a;
                self.state_mut().registers.a = 0;
                self.sub_a(value, false, true);
                Ok(8)
            }
            0x45 | 0x4D | 0x55 | 0x5D | 0x65 | 0x6D | 0x75 | 0x7D => {
                let target = self.pop_u16(bus)?;
                self.state_mut().pc = target;
                self.state_mut().iff1 = self.state().iff2;
                Ok(14)
            }
            0x46 | 0x4E | 0x66 | 0x6E => {
                self.state_mut().interrupt_mode = InterruptMode::Mode0;
                Ok(8)
            }
            0x56 | 0x76 => {
                self.state_mut().interrupt_mode = InterruptMode::Mode1;
                Ok(8)
            }
            0x5E | 0x7E => {
                self.state_mut().interrupt_mode = InterruptMode::Mode2;
                Ok(8)
            }
            0x47 => {
                self.state_mut().i = self.state().registers.a;
                Ok(9)
            }
            0x4F => {
                self.state_mut().r = self.state().registers.a;
                Ok(9)
            }
            0x57 => {
                let value = self.state().i;
                self.load_interrupt_register(value);
                Ok(9)
            }
            0x5F => {
                let value = self.state().r;
                self.load_interrupt_register(value);
                Ok(9)
            }
            0x67 | 0x6F => {
                self.rotate_decimal_nibbles(bus, opcode == 0x6F)?;
                Ok(18)
            }
            0xA0 | 0xA8 | 0xB0 | 0xB8 => self.block_transfer(bus, opcode),
            0xA1 | 0xA9 | 0xB1 | 0xB9 => self.block_compare(bus, opcode),
            0xA2 | 0xAA | 0xB2 | 0xBA => self.block_input(bus, opcode),
            0xA3 | 0xAB | 0xB3 | 0xBB => self.block_output(bus, opcode),
            // Every other ED encoding is an 8 T-state no-operation.
            _ => Ok(8),
        }
    }

    fn load_interrupt_register(&mut self, value: u8) {
        let carry = self.state().registers.f & FLAG_C;
        self.state_mut().registers.a = value;
        self.state_mut().registers.f = carry
            | (value & (FLAG_S | FLAG_XY))
            | if value == 0 { FLAG_Z } else { 0 }
            | if self.state().iff2 { FLAG_PV } else { 0 };
    }

    fn rotate_decimal_nibbles<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        left: bool,
    ) -> Result<(), Z80Error<B::Error>> {
        let address = self.state().registers.hl();
        let memory = self.read_memory(bus, address)?;
        let accumulator = self.state().registers.a;
        let (new_a, new_memory) = if left {
            (
                (accumulator & 0xF0) | (memory >> 4),
                (memory << 4) | (accumulator & 0x0F),
            )
        } else {
            (
                (accumulator & 0xF0) | (memory & 0x0F),
                ((accumulator & 0x0F) << 4) | (memory >> 4),
            )
        };
        self.write_memory(bus, address, new_memory)?;
        let carry = self.state().registers.f & FLAG_C;
        self.state_mut().registers.a = new_a;
        self.state_mut().registers.f = carry | szp_flags(new_a);
        Ok(())
    }

    fn block_transfer<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        opcode: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        let decrement = opcode & 0x08 != 0;
        let repeat = opcode & 0x10 != 0;
        let value = self.read_memory(bus, self.state().registers.hl())?;
        self.write_memory(bus, self.state().registers.de(), value)?;
        let delta = if decrement { -1 } else { 1 };
        let hl = self.state().registers.hl().wrapping_add_signed(delta);
        let de = self.state().registers.de().wrapping_add_signed(delta);
        let bc = self.state().registers.bc().wrapping_sub(1);
        self.state_mut().registers.set_hl(hl);
        self.state_mut().registers.set_de(de);
        self.state_mut().registers.set_bc(bc);
        let preserved = self.state().registers.f & (FLAG_S | FLAG_Z | FLAG_C);
        self.state_mut().registers.f = preserved | if bc != 0 { FLAG_PV } else { 0 };
        Ok(self.repeat_if(repeat && bc != 0))
    }

    fn block_compare<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        opcode: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        let decrement = opcode & 0x08 != 0;
        let repeat = opcode & 0x10 != 0;
        let value = self.read_memory(bus, self.state().registers.hl())?;
        let a = self.state().registers.a;
        let result = a.wrapping_sub(value);
        let bc = self.state().registers.bc().wrapping_sub(1);
        let delta = if decrement { -1 } else { 1 };
        let next_hl = self.state().registers.hl().wrapping_add_signed(delta);
        self.state_mut().registers.set_hl(next_hl);
        self.state_mut().registers.set_bc(bc);
        let carry = self.state().registers.f & FLAG_C;
        self.state_mut().registers.f = carry
            | FLAG_N
            | (result & FLAG_S)
            | if result == 0 { FLAG_Z } else { 0 }
            | if (a & 0x0F) < (value & 0x0F) {
                FLAG_H
            } else {
                0
            }
            | if bc != 0 { FLAG_PV } else { 0 };
        Ok(self.repeat_if(repeat && bc != 0 && result != 0))
    }

    fn block_input<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        opcode: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        let decrement = opcode & 0x08 != 0;
        let repeat = opcode & 0x10 != 0;
        let port = self.state().registers.bc();
        let value = self.input_port(bus, port)?;
        self.write_memory(bus, self.state().registers.hl(), value)?;
        let next_b = self.state().registers.b.wrapping_sub(1);
        let delta = if decrement { -1 } else { 1 };
        let next_hl = self.state().registers.hl().wrapping_add_signed(delta);
        self.state_mut().registers.b = next_b;
        self.state_mut().registers.set_hl(next_hl);
        self.set_documented_block_io_flags(next_b);
        Ok(self.repeat_if(repeat && next_b != 0))
    }

    fn block_output<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        opcode: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        let decrement = opcode & 0x08 != 0;
        let repeat = opcode & 0x10 != 0;
        let value = self.read_memory(bus, self.state().registers.hl())?;
        let next_b = self.state().registers.b.wrapping_sub(1);
        self.state_mut().registers.b = next_b;
        let port = self.state().registers.bc();
        self.output_port(bus, port, value)?;
        let delta = if decrement { -1 } else { 1 };
        let next_hl = self.state().registers.hl().wrapping_add_signed(delta);
        self.state_mut().registers.set_hl(next_hl);
        self.set_documented_block_io_flags(next_b);
        Ok(self.repeat_if(repeat && next_b != 0))
    }

    fn set_documented_block_io_flags(&mut self, next_b: u8) {
        // UM0080 defines N, Z, and preserved C here; S/H/PV are explicitly
        // unknown and are therefore cleared rather than guessed.
        let carry = self.state().registers.f & FLAG_C;
        self.state_mut().registers.f = carry | FLAG_N | if next_b == 0 { FLAG_Z } else { 0 };
    }

    fn repeat_if(&mut self, repeat: bool) -> u16 {
        if repeat {
            self.state_mut().pc = self.state().pc.wrapping_sub(2);
            21
        } else {
            16
        }
    }

    fn input_port<B: Z80Bus>(&mut self, bus: &mut B, port: u16) -> Result<u8, Z80Error<B::Error>> {
        bus.input_port(port).map_err(|source| Z80Error::Bus {
            operation: Z80BusOperation::InputPort { port },
            source,
        })
    }

    fn output_port<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        port: u16,
        value: u8,
    ) -> Result<(), Z80Error<B::Error>> {
        bus.output_port(port, value)
            .map_err(|source| Z80Error::Bus {
                operation: Z80BusOperation::OutputPort { port, value },
                source,
            })
    }
}
