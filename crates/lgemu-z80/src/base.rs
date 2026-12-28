use crate::{
    alu::{FLAG_C, FLAG_H, FLAG_N, FLAG_PV, FLAG_S, FLAG_XY, FLAG_Z},
    bus::Z80Bus,
    cpu::Z80Cpu,
    error::{Z80BusOperation, Z80Error, Z80Prefix},
};

impl Z80Cpu {
    pub(crate) fn execute_base<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        instruction_pc: u16,
        opcode: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        let x = opcode >> 6;
        let y = (opcode >> 3) & 7;
        let z = opcode & 7;
        let p = y >> 1;
        let q = y & 1;

        match x {
            0 => self.execute_base_x0(bus, y, z, p, q),
            1 if y == 6 && z == 6 => {
                self.state_mut().halted = true;
                Ok(4)
            }
            1 => {
                let value = self.read_register(bus, z)?;
                self.write_register(bus, y, value)?;
                Ok(if y == 6 || z == 6 { 7 } else { 4 })
            }
            2 => {
                let value = self.read_register(bus, z)?;
                self.execute_alu(y, value);
                Ok(if z == 6 { 7 } else { 4 })
            }
            _ => self.execute_base_x3(bus, instruction_pc, y, z, p, q),
        }
    }

    fn execute_base_x0<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        y: u8,
        z: u8,
        p: u8,
        q: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        match z {
            0 => self.execute_relative_control(bus, y),
            1 if q == 0 => {
                let value = self.fetch_u16(bus)?;
                self.set_pair(p, value);
                Ok(10)
            }
            1 => {
                let left = self.state().registers.hl();
                let right = self.pair(p);
                let result = self.add16(left, right);
                self.state_mut().registers.set_hl(result);
                Ok(11)
            }
            2 => self.execute_indirect_load(bus, p, q),
            3 => {
                let value = if q == 0 {
                    self.pair(p).wrapping_add(1)
                } else {
                    self.pair(p).wrapping_sub(1)
                };
                self.set_pair(p, value);
                Ok(6)
            }
            4 => {
                let value = self.read_register(bus, y)?;
                let result = self.increment8(value);
                self.write_register(bus, y, result)?;
                Ok(if y == 6 { 11 } else { 4 })
            }
            5 => {
                let value = self.read_register(bus, y)?;
                let result = self.decrement8(value);
                self.write_register(bus, y, result)?;
                Ok(if y == 6 { 11 } else { 4 })
            }
            6 => {
                let value = self.fetch_byte(bus)?;
                self.write_register(bus, y, value)?;
                Ok(if y == 6 { 10 } else { 7 })
            }
            _ => {
                self.execute_accumulator_control(y);
                Ok(4)
            }
        }
    }

    fn execute_relative_control<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        y: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        match y {
            0 => Ok(4),
            1 => {
                let main = self.state().registers;
                let alternate = self.state().alternate_registers;
                self.state_mut().registers.a = alternate.a;
                self.state_mut().registers.f = alternate.f;
                self.state_mut().alternate_registers.a = main.a;
                self.state_mut().alternate_registers.f = main.f;
                Ok(4)
            }
            2 => {
                let displacement = self.fetch_byte(bus)?;
                let next = self.state().registers.b.wrapping_sub(1);
                self.state_mut().registers.b = next;
                if next != 0 {
                    self.state_mut().pc = self.relative_target(displacement);
                    Ok(13)
                } else {
                    Ok(8)
                }
            }
            3 => {
                let displacement = self.fetch_byte(bus)?;
                self.state_mut().pc = self.relative_target(displacement);
                Ok(12)
            }
            _ => {
                let displacement = self.fetch_byte(bus)?;
                if self.condition(y - 4) {
                    self.state_mut().pc = self.relative_target(displacement);
                    Ok(12)
                } else {
                    Ok(7)
                }
            }
        }
    }

    fn execute_indirect_load<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        p: u8,
        q: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        let a = self.state().registers.a;
        match (q, p) {
            (0, 0) => {
                self.write_memory(bus, self.state().registers.bc(), a)?;
                Ok(7)
            }
            (0, 1) => {
                self.write_memory(bus, self.state().registers.de(), a)?;
                Ok(7)
            }
            (0, 2) => {
                let address = self.fetch_u16(bus)?;
                self.write_u16(bus, address, self.state().registers.hl())?;
                Ok(16)
            }
            (0, _) => {
                let address = self.fetch_u16(bus)?;
                self.write_memory(bus, address, a)?;
                Ok(13)
            }
            (1, 0) => {
                let value = self.read_memory(bus, self.state().registers.bc())?;
                self.state_mut().registers.a = value;
                Ok(7)
            }
            (1, 1) => {
                let value = self.read_memory(bus, self.state().registers.de())?;
                self.state_mut().registers.a = value;
                Ok(7)
            }
            (1, 2) => {
                let address = self.fetch_u16(bus)?;
                let value = self.read_u16(bus, address)?;
                self.state_mut().registers.set_hl(value);
                Ok(16)
            }
            (1, _) => {
                let address = self.fetch_u16(bus)?;
                let value = self.read_memory(bus, address)?;
                self.state_mut().registers.a = value;
                Ok(13)
            }
            _ => unreachable!(),
        }
    }

    fn execute_accumulator_control(&mut self, y: u8) {
        match y {
            0..=3 => self.rotate_accumulator(y),
            4 => self.daa(),
            5 => {
                self.state_mut().registers.a = !self.state().registers.a;
                let a = self.state().registers.a;
                let preserved = self.state().registers.f & (FLAG_S | FLAG_Z | FLAG_PV | FLAG_C);
                self.state_mut().registers.f = preserved | (a & FLAG_XY) | FLAG_H | FLAG_N;
            }
            6 => {
                let a = self.state().registers.a;
                let preserved = self.state().registers.f & (FLAG_S | FLAG_Z | FLAG_PV);
                self.state_mut().registers.f = preserved | (a & FLAG_XY) | FLAG_C;
            }
            _ => {
                let a = self.state().registers.a;
                let old_carry = self.state().registers.f & FLAG_C;
                let preserved = self.state().registers.f & (FLAG_S | FLAG_Z | FLAG_PV);
                self.state_mut().registers.f =
                    preserved | (a & FLAG_XY) | if old_carry != 0 { FLAG_H } else { FLAG_C };
            }
        }
    }

    fn execute_base_x3<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        instruction_pc: u16,
        y: u8,
        z: u8,
        p: u8,
        q: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        match z {
            0 => {
                if self.condition(y) {
                    self.state_mut().pc = self.pop_u16(bus)?;
                    Ok(11)
                } else {
                    Ok(5)
                }
            }
            1 if q == 0 => {
                let value = self.pop_u16(bus)?;
                self.set_pair2(p, value);
                Ok(10)
            }
            1 => self.execute_misc_control(bus, instruction_pc, p),
            2 => {
                let address = self.fetch_u16(bus)?;
                if self.condition(y) {
                    self.state_mut().pc = address;
                }
                Ok(10)
            }
            3 => self.execute_misc_x3(bus, instruction_pc, y),
            4 => {
                let address = self.fetch_u16(bus)?;
                if self.condition(y) {
                    self.push_u16(bus, self.state().pc)?;
                    self.state_mut().pc = address;
                    Ok(17)
                } else {
                    Ok(10)
                }
            }
            5 if q == 0 => {
                self.push_u16(bus, self.pair2(p))?;
                Ok(11)
            }
            5 if p == 0 => {
                let address = self.fetch_u16(bus)?;
                self.push_u16(bus, self.state().pc)?;
                self.state_mut().pc = address;
                Ok(17)
            }
            5 => Err(self.unsupported(instruction_pc, Z80Prefix::None, 0xC5 | (y << 3))),
            6 => {
                let value = self.fetch_byte(bus)?;
                self.execute_alu(y, value);
                Ok(7)
            }
            _ => {
                self.push_u16(bus, self.state().pc)?;
                self.state_mut().pc = u16::from(y) << 3;
                Ok(11)
            }
        }
    }

    fn execute_misc_control<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        instruction_pc: u16,
        p: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        match p {
            0 => {
                self.state_mut().pc = self.pop_u16(bus)?;
                Ok(10)
            }
            1 => {
                let main = self.state().registers;
                let alternate = self.state().alternate_registers;
                self.state_mut().registers.set_bc(alternate.bc());
                self.state_mut().registers.set_de(alternate.de());
                self.state_mut().registers.set_hl(alternate.hl());
                self.state_mut().alternate_registers.set_bc(main.bc());
                self.state_mut().alternate_registers.set_de(main.de());
                self.state_mut().alternate_registers.set_hl(main.hl());
                Ok(4)
            }
            2 => {
                self.state_mut().pc = self.state().registers.hl();
                Ok(4)
            }
            3 => {
                self.state_mut().sp = self.state().registers.hl();
                Ok(6)
            }
            _ => Err(self.unsupported(instruction_pc, Z80Prefix::None, 0xC9 | (p << 4))),
        }
    }

    fn execute_misc_x3<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        instruction_pc: u16,
        y: u8,
    ) -> Result<u16, Z80Error<B::Error>> {
        match y {
            0 => {
                let address = self.fetch_u16(bus)?;
                self.state_mut().pc = address;
                Ok(10)
            }
            1 => Err(self.unsupported(instruction_pc, Z80Prefix::None, 0xCB)),
            2 => {
                let low_port = self.fetch_byte(bus)?;
                let a = self.state().registers.a;
                let port = u16::from_be_bytes([a, low_port]);
                bus.output_port(port, a).map_err(|source| Z80Error::Bus {
                    operation: Z80BusOperation::OutputPort { port, value: a },
                    source,
                })?;
                Ok(11)
            }
            3 => {
                let low_port = self.fetch_byte(bus)?;
                let port = u16::from_be_bytes([self.state().registers.a, low_port]);
                let value = bus.input_port(port).map_err(|source| Z80Error::Bus {
                    operation: Z80BusOperation::InputPort { port },
                    source,
                })?;
                self.state_mut().registers.a = value;
                Ok(11)
            }
            4 => {
                let stack = self.read_u16(bus, self.state().sp)?;
                let hl = self.state().registers.hl();
                self.write_u16(bus, self.state().sp, hl)?;
                self.state_mut().registers.set_hl(stack);
                Ok(19)
            }
            5 => {
                let de = self.state().registers.de();
                let hl = self.state().registers.hl();
                self.state_mut().registers.set_de(hl);
                self.state_mut().registers.set_hl(de);
                Ok(4)
            }
            6 => {
                self.state_mut().iff1 = false;
                self.state_mut().iff2 = false;
                self.state_mut().ei_delay = 0;
                Ok(4)
            }
            _ => {
                self.state_mut().iff1 = true;
                self.state_mut().iff2 = true;
                self.state_mut().ei_delay = 2;
                Ok(4)
            }
        }
    }

    pub(crate) fn pair(&self, code: u8) -> u16 {
        match code & 3 {
            0 => self.state().registers.bc(),
            1 => self.state().registers.de(),
            2 => self.state().registers.hl(),
            _ => self.state().sp,
        }
    }

    pub(crate) fn set_pair(&mut self, code: u8, value: u16) {
        match code & 3 {
            0 => self.state_mut().registers.set_bc(value),
            1 => self.state_mut().registers.set_de(value),
            2 => self.state_mut().registers.set_hl(value),
            _ => self.state_mut().sp = value,
        }
    }

    pub(crate) fn pair2(&self, code: u8) -> u16 {
        match code & 3 {
            0 => self.state().registers.bc(),
            1 => self.state().registers.de(),
            2 => self.state().registers.hl(),
            _ => self.state().registers.af(),
        }
    }

    pub(crate) fn set_pair2(&mut self, code: u8, value: u16) {
        match code & 3 {
            0 => self.state_mut().registers.set_bc(value),
            1 => self.state_mut().registers.set_de(value),
            2 => self.state_mut().registers.set_hl(value),
            _ => self.state_mut().registers.set_af(value),
        }
    }

    pub(crate) fn read_register<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        code: u8,
    ) -> Result<u8, Z80Error<B::Error>> {
        Ok(match code & 7 {
            0 => self.state().registers.b,
            1 => self.state().registers.c,
            2 => self.state().registers.d,
            3 => self.state().registers.e,
            4 => self.state().registers.h,
            5 => self.state().registers.l,
            6 => self.read_memory(bus, self.state().registers.hl())?,
            _ => self.state().registers.a,
        })
    }

    pub(crate) fn write_register<B: Z80Bus>(
        &mut self,
        bus: &mut B,
        code: u8,
        value: u8,
    ) -> Result<(), Z80Error<B::Error>> {
        match code & 7 {
            0 => self.state_mut().registers.b = value,
            1 => self.state_mut().registers.c = value,
            2 => self.state_mut().registers.d = value,
            3 => self.state_mut().registers.e = value,
            4 => self.state_mut().registers.h = value,
            5 => self.state_mut().registers.l = value,
            6 => self.write_memory(bus, self.state().registers.hl(), value)?,
            _ => self.state_mut().registers.a = value,
        }
        Ok(())
    }
}
