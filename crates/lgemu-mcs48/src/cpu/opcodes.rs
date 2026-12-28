//! Opcode execution and the port/expander transfers it drives.

use super::{
    AC_FLAG, BS_FLAG, C_FLAG, ExpanderOp, F0_FLAG, Mcs48Cpu, PC_A11, PC_PAGE_MASK, PSW_BIT3,
    TimeCount,
};
use crate::bus::{Mcs48Bus, Mcs48Port};

impl Mcs48Cpu {
    /// 8243 transfer: code and port on P20-P23, `PROG` low, data nibble on
    /// P20-P23 (or P20-P23 floated and read back), `PROG` high.
    fn expander<B: Mcs48Bus>(&mut self, op: ExpanderOp, opcode: u8, bus: &mut B) {
        self.p2 = (self.p2 & 0xf0) | ((op as u8) << 2) | (opcode & 0x03);
        bus.write_port(Mcs48Port::P2, self.p2);
        bus.write_prog(false);
        if op == ExpanderOp::Read {
            self.p2 |= 0x0f;
            bus.write_port(Mcs48Port::P2, self.p2);
            self.a = bus.read_port(Mcs48Port::P2) & 0x0f;
        } else {
            self.p2 = (self.p2 & 0xf0) | (self.a & 0x0f);
            bus.write_port(Mcs48Port::P2, self.p2);
        }
        bus.write_prog(true);
    }

    fn set_port<B: Mcs48Bus>(&mut self, port: Mcs48Port, value: u8, bus: &mut B) {
        match port {
            Mcs48Port::P1 => self.p1 = value,
            Mcs48Port::P2 => self.p2 = value,
        }
        bus.write_port(port, value);
    }

    fn decimal_adjust(&mut self) {
        if self.a & 0x0f > 0x09 || self.psw & AC_FLAG != 0 {
            if self.a > 0xf9 {
                self.psw |= C_FLAG;
            }
            self.a = self.a.wrapping_add(0x06);
        }
        if self.a & 0xf0 > 0x90 || self.carry() {
            self.a = self.a.wrapping_add(0x60);
            self.psw |= C_FLAG;
        }
    }

    pub(super) fn execute<B: Mcs48Bus>(&mut self, opcode: u8, bus: &mut B) {
        let page = u16::from(opcode >> 5) << 8;
        match opcode {
            _ if opcode & 0x1f == 0x04 => {
                let low = self.fetch(bus);
                self.jump(page | u16::from(low));
            }
            _ if opcode & 0x1f == 0x14 => {
                let low = self.fetch(bus);
                self.call(page | u16::from(low));
            }
            _ if opcode & 0x1f == 0x12 => {
                self.conditional_jump(self.a & (1 << (opcode >> 5)) != 0, bus)
            }
            0x00 | 0x75 => {} // NOP; ENT0 CLK (T0 clock output is not modeled)
            0x02 => bus.write_bus(self.a),
            0x03 | 0x13 => {
                let value = self.fetch(bus);
                self.add(value, opcode == 0x13 && self.carry());
            }
            0x05 => self.external_irq_enabled = true,
            0x07 => self.a = self.a.wrapping_sub(1),
            0x08 => self.a = bus.read_bus(),
            0x09 => self.a = bus.read_port(Mcs48Port::P1) & self.p1,
            0x0a => self.a = bus.read_port(Mcs48Port::P2) & self.p2,
            0x0c..=0x0f => self.expander(ExpanderOp::Read, opcode, bus),
            0x10 | 0x11 => {
                let address = self.indirect(opcode);
                self.write_ram(address, self.read_ram(address).wrapping_add(1));
            }
            0x15 => self.external_irq_enabled = false,
            0x16 => {
                self.conditional_jump(self.timer_flag, bus);
                self.timer_flag = false;
            }
            0x17 => self.a = self.a.wrapping_add(1),
            0x18..=0x1f => self.set_register(opcode, self.register(opcode).wrapping_add(1)),
            0x20 | 0x21 => {
                let address = self.indirect(opcode);
                let value = self.read_ram(address);
                self.write_ram(address, self.a);
                self.a = value;
            }
            0x23 => self.a = self.fetch(bus),
            0x25 => self.timer_irq_enabled = true,
            0x26 => {
                let t0 = bus.read_test(0);
                self.conditional_jump(!t0, bus);
            }
            0x27 => self.a = 0,
            0x28..=0x2f => {
                let value = self.register(opcode);
                self.set_register(opcode, self.a);
                self.a = value;
            }
            0x30 | 0x31 => {
                let address = self.indirect(opcode);
                let value = self.read_ram(address);
                self.write_ram(address, (value & 0xf0) | (self.a & 0x0f));
                self.a = (self.a & 0xf0) | (value & 0x0f);
            }
            0x35 => {
                self.timer_irq_enabled = false;
                self.timer_overflow = false;
            }
            0x36 => {
                let t0 = bus.read_test(0);
                self.conditional_jump(t0, bus);
            }
            0x37 => self.a = !self.a,
            0x39 => self.set_port(Mcs48Port::P1, self.a, bus),
            0x3a => self.set_port(Mcs48Port::P2, self.a, bus),
            0x3c..=0x3f => self.expander(ExpanderOp::Write, opcode, bus),
            0x40 | 0x41 => self.a |= self.read_ram(self.indirect(opcode)),
            0x42 => self.a = self.timer,
            0x43 => self.a |= self.fetch(bus),
            0x45 => {
                if self.time_count != TimeCount::Counter {
                    self.t1_history = u8::from(bus.read_test(1));
                }
                self.time_count = TimeCount::Counter;
            }
            0x46 => {
                let t1 = bus.read_test(1);
                self.conditional_jump(!t1, bus);
            }
            0x47 => self.a = self.a.rotate_left(4),
            0x48..=0x4f => self.a |= self.register(opcode),
            0x50 | 0x51 => self.a &= self.read_ram(self.indirect(opcode)),
            0x53 => self.a &= self.fetch(bus),
            0x55 => {
                self.time_count = TimeCount::Timer;
                self.prescaler = 0;
            }
            0x56 => {
                let t1 = bus.read_test(1);
                self.conditional_jump(t1, bus);
            }
            0x57 => self.decimal_adjust(),
            0x58..=0x5f => self.a &= self.register(opcode),
            0x60 | 0x61 => self.add(self.read_ram(self.indirect(opcode)), false),
            0x62 => self.timer = self.a,
            0x65 => self.time_count = TimeCount::Stopped,
            0x67 => {
                let carry_out = self.a & 0x01 != 0;
                self.a = (self.a >> 1) | (self.psw & C_FLAG);
                self.set_carry(carry_out);
            }
            0x68..=0x6f => self.add(self.register(opcode), false),
            0x70 | 0x71 => self.add(self.read_ram(self.indirect(opcode)), self.carry()),
            0x76 => self.conditional_jump(self.f1, bus),
            0x77 => self.a = self.a.rotate_right(1),
            0x78..=0x7f => self.add(self.register(opcode), self.carry()),
            0x80 | 0x81 => self.a = bus.read_external(self.indirect(opcode)),
            0x83 => self.pop_pc(false),
            0x85 => self.psw &= !F0_FLAG,
            0x86 => {
                self.irq_polled = !self.irq_line;
                self.conditional_jump(self.irq_line, bus);
            }
            0x88 | 0x98 => {
                let value = self.fetch(bus);
                let current = bus.read_bus();
                let result = if opcode == 0x88 {
                    current | value
                } else {
                    current & value
                };
                bus.write_bus(result);
            }
            0x89 => {
                let value = self.p1 | self.fetch(bus);
                self.set_port(Mcs48Port::P1, value, bus);
            }
            0x8a => {
                let value = self.p2 | self.fetch(bus);
                self.set_port(Mcs48Port::P2, value, bus);
            }
            0x8c..=0x8f => self.expander(ExpanderOp::Or, opcode, bus),
            0x90 | 0x91 => bus.write_external(self.indirect(opcode), self.a),
            0x93 => {
                self.irq_in_progress = false;
                self.pop_pc(true);
            }
            0x95 => self.psw ^= F0_FLAG,
            0x96 => self.conditional_jump(self.a != 0, bus),
            0x97 => self.psw &= !C_FLAG,
            0x99 => {
                let value = self.p1 & self.fetch(bus);
                self.set_port(Mcs48Port::P1, value, bus);
            }
            0x9a => {
                let value = self.p2 & self.fetch(bus);
                self.set_port(Mcs48Port::P2, value, bus);
            }
            0x9c..=0x9f => self.expander(ExpanderOp::And, opcode, bus),
            0xa0 | 0xa1 => self.write_ram(self.indirect(opcode), self.a),
            0xa3 => self.a = bus.read_program((self.pc & PC_PAGE_MASK) | u16::from(self.a)),
            0xa5 => self.f1 = false,
            0xa7 => self.psw ^= C_FLAG,
            0xa8..=0xaf => self.set_register(opcode, self.a),
            0xb0 | 0xb1 => {
                let value = self.fetch(bus);
                self.write_ram(self.indirect(opcode), value);
            }
            0xb3 => {
                let page = self.pc & PC_PAGE_MASK;
                self.pc = page | u16::from(bus.read_program(page | u16::from(self.a)));
            }
            0xb5 => self.f1 = !self.f1,
            0xb6 => self.conditional_jump(self.psw & F0_FLAG != 0, bus),
            0xb8..=0xbf => {
                let value = self.fetch(bus);
                self.set_register(opcode, value);
            }
            0xc5 => self.psw &= !BS_FLAG,
            0xc6 => self.conditional_jump(self.a == 0, bus),
            0xc7 => self.a = self.psw(),
            0xc8..=0xcf => self.set_register(opcode, self.register(opcode).wrapping_sub(1)),
            0xd0 | 0xd1 => self.a ^= self.read_ram(self.indirect(opcode)),
            0xd3 => self.a ^= self.fetch(bus),
            0xd5 => self.psw |= BS_FLAG,
            0xd7 => self.psw = self.a & !PSW_BIT3,
            0xd8..=0xdf => self.a ^= self.register(opcode),
            0xe3 => self.a = bus.read_program(0x300 | u16::from(self.a)),
            0xe5 => self.a11 = 0,
            0xe6 => self.conditional_jump(!self.carry(), bus),
            0xe7 => self.a = self.a.rotate_left(1),
            0xe8..=0xef => {
                let value = self.register(opcode).wrapping_sub(1);
                self.set_register(opcode, value);
                self.conditional_jump(value != 0, bus);
            }
            0xf0 | 0xf1 => self.a = self.read_ram(self.indirect(opcode)),
            0xf5 => self.a11 = PC_A11,
            0xf6 => self.conditional_jump(self.carry(), bus),
            0xf7 => {
                let carry_out = self.a & 0x80 != 0;
                self.a = (self.a << 1) | u8::from(self.carry());
                self.set_carry(carry_out);
            }
            0xf8..=0xff => self.a = self.register(opcode),
            // Unassigned opcodes execute as one-cycle no-ops.
            _ => {}
        }
    }

    fn set_carry(&mut self, carry: bool) {
        if carry {
            self.psw |= C_FLAG;
        } else {
            self.psw &= !C_FLAG;
        }
    }
}
