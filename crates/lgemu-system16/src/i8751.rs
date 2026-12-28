//! Intel 8751 (MCS-51) core for the System 16 protection MCU, after MAME
//! `mcs51.cpp`: the full instruction set, timers 0/1, external interrupts
//! INT0/INT1 and the two-level interrupt priority. The serial port is not
//! wired on these boards and is not modelled.

/// Board side of the MCU: ports P0-P3 and the MOVX data space.
pub trait Mcs51Bus {
    fn port_in(&mut self, port: usize) -> u8;
    fn port_out(&mut self, port: usize, value: u8);
    fn movx_read(&mut self, address: u16) -> u8;
    fn movx_write(&mut self, address: u16, value: u8);
}

const P0: u8 = 0x80;
const SP: u8 = 0x81;
const DPL: u8 = 0x82;
const DPH: u8 = 0x83;
const TCON: u8 = 0x88;
const TMOD: u8 = 0x89;
const TL0: u8 = 0x8a;
const TL1: u8 = 0x8b;
const TH0: u8 = 0x8c;
const TH1: u8 = 0x8d;
const P1: u8 = 0x90;
const SCON: u8 = 0x98;
const P2: u8 = 0xa0;
const IE: u8 = 0xa8;
const P3: u8 = 0xb0;
const IP: u8 = 0xb8;
const PSW: u8 = 0xd0;
const ACC: u8 = 0xe0;
const B: u8 = 0xf0;

const CY: u8 = 0x80;
const AC: u8 = 0x40;
const OV: u8 = 0x04;

#[rustfmt::skip]
const CYCLES: [u8; 256] = [
    1,2,2,1,1,1,1,1, 1,1,1,1,1,1,1,1,
    2,2,2,1,1,1,1,1, 1,1,1,1,1,1,1,1,
    2,2,2,1,1,1,1,1, 1,1,1,1,1,1,1,1,
    2,2,2,1,1,1,1,1, 1,1,1,1,1,1,1,1,
    2,2,1,2,1,1,1,1, 1,1,1,1,1,1,1,1,
    2,2,1,2,1,1,1,1, 1,1,1,1,1,1,1,1,
    2,2,1,2,1,1,1,1, 1,1,1,1,1,1,1,1,
    2,2,2,2,1,2,1,1, 1,1,1,1,1,1,1,1,
    2,2,2,2,4,2,2,2, 2,2,2,2,2,2,2,2,
    2,2,2,2,1,1,1,1, 1,1,1,1,1,1,1,1,
    2,2,1,2,4,1,2,2, 2,2,2,2,2,2,2,2,
    2,2,1,1,2,2,2,2, 2,2,2,2,2,2,2,2,
    2,2,1,1,1,1,1,1, 1,1,1,1,1,1,1,1,
    2,2,1,1,1,2,1,1, 2,2,2,2,2,2,2,2,
    2,2,2,2,1,1,1,1, 1,1,1,1,1,1,1,1,
    2,2,2,2,1,1,1,1, 1,1,1,1,1,1,1,1,
];

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct I8751 {
    /// Internal EPROM (restored from media, not saved).
    #[serde(skip)]
    rom: Vec<u8>,
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, u8, 256>")]
    iram: Vec<u8>,
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, u8, 128>")]
    sfr: Vec<u8>,
    pc: u16,
    /// INT0/INT1 input lines (true = asserted).
    int_lines: [bool; 2],
    /// Interrupt-in-progress flip-flops: bit 0 low priority, bit 1 high.
    irq_active: u8,
    /// One instruction runs after RETI before another interrupt is taken.
    irq_blocked: bool,
    /// Machine cycles owed (positive) or run ahead (negative).
    budget: i64,
}

impl I8751 {
    pub fn new(rom: Vec<u8>) -> Self {
        let mut mcu = Self {
            rom,
            iram: vec![0; 256],
            sfr: vec![0; 128],
            pc: 0,
            int_lines: [false; 2],
            irq_active: 0,
            irq_blocked: false,
            budget: 0,
        };
        mcu.reset_registers();
        mcu
    }

    pub(crate) fn set_rom(&mut self, rom: Vec<u8>) {
        self.rom = rom;
    }

    pub(crate) fn rom(&self) -> &[u8] {
        &self.rom
    }

    fn reset_registers(&mut self) {
        self.sfr.fill(0);
        for port in [P0, P1, P2, P3] {
            self.sfr[usize::from(port - 0x80)] = 0xff;
        }
        self.sfr[usize::from(SP - 0x80)] = 0x07;
        self.pc = 0;
        self.irq_active = 0;
        self.irq_blocked = false;
    }

    /// MCU reset: registers return to their reset values and the ports drive
    /// 0xff (MAME `device_reset` writes P0-P3 through the port callbacks).
    pub fn reset(&mut self, bus: &mut impl Mcs51Bus) {
        self.reset_registers();
        self.budget = 0;
        for port in 0..4 {
            bus.port_out(port, 0xff);
        }
    }

    #[cfg(test)]
    pub(crate) const fn pc(&self) -> u16 {
        self.pc
    }

    /// Drives INT0 (`line` 0) or INT1 (`line` 1); edge mode latches IEx on
    /// assertion, level mode follows the line when interrupts are polled.
    pub fn set_int_line(&mut self, line: usize, asserted: bool) {
        let previous = self.int_lines[line];
        self.int_lines[line] = asserted;
        let (it, ie) = if line == 0 {
            (0x01, 0x02)
        } else {
            (0x04, 0x08)
        };
        if self.sfr_raw(TCON) & it != 0 && asserted && !previous {
            *self.sfr_mut(TCON) |= ie;
        }
    }

    /// Runs `cycles` machine cycles (carrying any overrun into the next call).
    pub fn run(&mut self, cycles: i64, bus: &mut impl Mcs51Bus) {
        self.budget += cycles;
        while self.budget > 0 {
            let mut spent = self.check_interrupts();
            spent += self.step(bus);
            self.budget -= i64::from(spent);
            self.update_timers(spent);
        }
    }

    fn sfr_raw(&self, address: u8) -> u8 {
        self.sfr[usize::from(address & 0x7f)]
    }

    fn sfr_mut(&mut self, address: u8) -> &mut u8 {
        &mut self.sfr[usize::from(address & 0x7f)]
    }

    fn acc(&self) -> u8 {
        self.sfr_raw(ACC)
    }

    fn set_acc(&mut self, value: u8) {
        *self.sfr_mut(ACC) = value;
    }

    fn psw(&self) -> u8 {
        self.sfr_raw(PSW)
    }

    fn carry(&self) -> u8 {
        self.psw() >> 7
    }

    fn set_flag(&mut self, flag: u8, set: bool) {
        let psw = self.sfr_mut(PSW);
        if set {
            *psw |= flag;
        } else {
            *psw &= !flag;
        }
    }

    fn dptr(&self) -> u16 {
        u16::from_be_bytes([self.sfr_raw(DPH), self.sfr_raw(DPL)])
    }

    fn set_dptr(&mut self, value: u16) {
        let [high, low] = value.to_be_bytes();
        *self.sfr_mut(DPH) = high;
        *self.sfr_mut(DPL) = low;
    }

    fn code(&self, address: u16) -> u8 {
        self.rom.get(usize::from(address)).copied().unwrap_or(0)
    }

    fn fetch(&mut self) -> u8 {
        let byte = self.code(self.pc);
        self.pc = self.pc.wrapping_add(1);
        byte
    }

    fn reg_address(&self, n: u8) -> u8 {
        (self.psw() & 0x18) | (n & 7)
    }

    fn reg(&self, n: u8) -> u8 {
        self.iram[usize::from(self.reg_address(n))]
    }

    fn set_reg(&mut self, n: u8, value: u8) {
        let address = self.reg_address(n);
        self.iram[usize::from(address)] = value;
    }

    fn indirect(&self, op: u8) -> u8 {
        self.reg(op & 1)
    }

    fn port_index(address: u8) -> Option<usize> {
        match address {
            P0 => Some(0),
            P1 => Some(1),
            P2 => Some(2),
            P3 => Some(3),
            _ => None,
        }
    }

    /// Direct-address read; ports read their pins (latch AND input).
    fn read_direct(&mut self, address: u8, bus: &mut impl Mcs51Bus) -> u8 {
        if address < 0x80 {
            return self.iram[usize::from(address)];
        }
        if let Some(port) = Self::port_index(address) {
            let mut pins = self.sfr_raw(address) & bus.port_in(port);
            if port == 3 {
                // P3.2 / P3.3 are the active-low /INT0 and /INT1 pins.
                if self.int_lines[0] {
                    pins &= !0x04;
                }
                if self.int_lines[1] {
                    pins &= !0x08;
                }
            }
            return pins;
        }
        if address == PSW {
            let parity = (self.acc().count_ones() & 1) as u8;
            return (self.psw() & !1) | parity;
        }
        self.sfr_raw(address)
    }

    /// Read-modify-write read: ports return their output latch.
    fn read_latch(&mut self, address: u8, bus: &mut impl Mcs51Bus) -> u8 {
        if Self::port_index(address).is_some() {
            return self.sfr_raw(address);
        }
        self.read_direct(address, bus)
    }

    fn write_direct(&mut self, address: u8, value: u8, bus: &mut impl Mcs51Bus) {
        if address < 0x80 {
            self.iram[usize::from(address)] = value;
            return;
        }
        *self.sfr_mut(address) = value;
        if let Some(port) = Self::port_index(address) {
            bus.port_out(port, value);
        }
    }

    fn bit_location(bit: u8) -> (u8, u8) {
        let address = if bit < 0x80 {
            0x20 + (bit >> 3)
        } else {
            bit & 0xf8
        };
        (address, 1 << (bit & 7))
    }

    fn read_bit(&mut self, bit: u8, bus: &mut impl Mcs51Bus) -> bool {
        let (address, mask) = Self::bit_location(bit);
        self.read_direct(address, bus) & mask != 0
    }

    fn write_bit(&mut self, bit: u8, set: bool, bus: &mut impl Mcs51Bus) {
        let (address, mask) = Self::bit_location(bit);
        let value = self.read_latch(address, bus);
        let value = if set { value | mask } else { value & !mask };
        self.write_direct(address, value, bus);
    }

    fn push(&mut self, value: u8) {
        let sp = self.sfr_raw(SP).wrapping_add(1);
        *self.sfr_mut(SP) = sp;
        self.iram[usize::from(sp)] = value;
    }

    fn pop(&mut self) -> u8 {
        let sp = self.sfr_raw(SP);
        *self.sfr_mut(SP) = sp.wrapping_sub(1);
        self.iram[usize::from(sp)]
    }

    fn push_pc(&mut self) {
        let [high, low] = self.pc.to_be_bytes();
        self.push(low);
        self.push(high);
    }

    fn relative_jump(&mut self, offset: u8) {
        self.pc = self.pc.wrapping_add(offset as i8 as u16);
    }

    /// Source operand for the `xx4`-`xxF` ALU column: #imm, direct, @Ri, Rn.
    fn alu_source(&mut self, op: u8, bus: &mut impl Mcs51Bus) -> u8 {
        match op & 0x0f {
            0x4 => self.fetch(),
            0x5 => {
                let address = self.fetch();
                self.read_direct(address, bus)
            }
            0x6 | 0x7 => self.iram[usize::from(self.indirect(op))],
            _ => self.reg(op & 7),
        }
    }

    fn add(&mut self, value: u8, carry_in: u8) {
        let a = self.acc();
        let result = u16::from(a) + u16::from(value) + u16::from(carry_in);
        let r = result as u8;
        self.set_flag(CY, result > 0xff);
        self.set_flag(AC, (a & 0x0f) + (value & 0x0f) + carry_in > 0x0f);
        self.set_flag(OV, (a ^ r) & (value ^ r) & 0x80 != 0);
        self.set_acc(r);
    }

    fn subb(&mut self, value: u8) {
        let a = self.acc();
        let carry_in = self.carry();
        let result = i16::from(a) - i16::from(value) - i16::from(carry_in);
        let r = result as u8;
        self.set_flag(CY, result < 0);
        self.set_flag(AC, (a & 0x0f) < (value & 0x0f) + carry_in);
        self.set_flag(OV, (a ^ value) & (a ^ r) & 0x80 != 0);
        self.set_acc(r);
    }

    fn check_interrupts(&mut self) -> u8 {
        let tcon = self.sfr_raw(TCON);
        // Level-triggered inputs: IEx follows the line.
        let mut tcon_new = tcon;
        if tcon & 0x01 == 0 {
            tcon_new = (tcon_new & !0x02) | if self.int_lines[0] { 0x02 } else { 0 };
        }
        if tcon & 0x04 == 0 {
            tcon_new = (tcon_new & !0x08) | if self.int_lines[1] { 0x08 } else { 0 };
        }
        *self.sfr_mut(TCON) = tcon_new;
        if self.irq_blocked {
            self.irq_blocked = false;
            return 0;
        }
        let ie = self.sfr_raw(IE);
        if ie & 0x80 == 0 || self.irq_active & 2 != 0 {
            return 0;
        }
        let scon = self.sfr_raw(SCON);
        let pending = [
            (tcon_new & 0x02 != 0 && ie & 0x01 != 0, 0x01_u8, 0x03_u16),
            (tcon_new & 0x20 != 0 && ie & 0x02 != 0, 0x02, 0x0b),
            (tcon_new & 0x08 != 0 && ie & 0x04 != 0, 0x04, 0x13),
            (tcon_new & 0x80 != 0 && ie & 0x08 != 0, 0x08, 0x1b),
            (scon & 0x03 != 0 && ie & 0x10 != 0, 0x10, 0x23),
        ];
        let ip = self.sfr_raw(IP);
        let chosen = pending
            .iter()
            .find(|(ready, mask, _)| *ready && ip & mask != 0)
            .or_else(|| {
                (self.irq_active == 0)
                    .then(|| {
                        pending
                            .iter()
                            .find(|(ready, mask, _)| *ready && ip & mask == 0)
                    })
                    .flatten()
            })
            .copied();
        let Some((_, mask, vector)) = chosen else {
            return 0;
        };
        self.irq_active |= if ip & mask != 0 { 2 } else { 1 };
        let tcon = self.sfr_mut(TCON);
        match vector {
            0x03 if *tcon & 0x01 != 0 => *tcon &= !0x02,
            0x13 if *tcon & 0x04 != 0 => *tcon &= !0x08,
            0x0b => *tcon &= !0x20,
            0x1b => *tcon &= !0x80,
            _ => {}
        }
        self.push_pc();
        self.pc = vector;
        2
    }

    fn update_timers(&mut self, cycles: u8) {
        let tmod = self.sfr_raw(TMOD);
        let tcon = self.sfr_raw(TCON);
        let cycles = u32::from(cycles);
        for timer in 0..2 {
            let mode_bits = tmod >> (4 * timer);
            let run = tcon & (0x10 << (2 * timer)) != 0;
            let gate_ok = mode_bits & 0x08 == 0 || !self.int_lines[timer];
            let counter = mode_bits & 0x04 != 0;
            let mode = mode_bits & 3;
            let (tl, th, tf) = if timer == 0 {
                (TL0, TH0, 0x20)
            } else {
                (TL1, TH1, 0x80)
            };
            if timer == 1 && tmod & 3 == 3 {
                // Timer 0 mode 3: TH0 is an 8-bit timer run by TR1 with TF1.
                if tcon & 0x40 != 0 {
                    let value = u32::from(self.sfr_raw(TH0)) + cycles;
                    *self.sfr_mut(TH0) = value as u8;
                    if value > 0xff {
                        *self.sfr_mut(TCON) |= 0x80;
                    }
                }
                if mode == 3 {
                    continue;
                }
            }
            if !run || !gate_ok || counter {
                continue;
            }
            let overflow = match mode {
                0 => {
                    let value = (u32::from(self.sfr_raw(th)) << 5
                        | u32::from(self.sfr_raw(tl) & 0x1f))
                        + cycles;
                    *self.sfr_mut(th) = (value >> 5) as u8;
                    *self.sfr_mut(tl) = (self.sfr_raw(tl) & 0xe0) | (value as u8 & 0x1f);
                    value > 0x1fff
                }
                1 => {
                    let value =
                        (u32::from(self.sfr_raw(th)) << 8 | u32::from(self.sfr_raw(tl))) + cycles;
                    *self.sfr_mut(th) = (value >> 8) as u8;
                    *self.sfr_mut(tl) = value as u8;
                    value > 0xffff
                }
                2 => {
                    let value = u32::from(self.sfr_raw(tl)) + cycles;
                    let overflow = value > 0xff;
                    *self.sfr_mut(tl) = if overflow {
                        self.sfr_raw(th).wrapping_add((value - 0x100) as u8)
                    } else {
                        value as u8
                    };
                    overflow
                }
                _ => {
                    // Mode 3 (timer 0 only): TL0 is an 8-bit timer.
                    if timer == 1 {
                        false
                    } else {
                        let value = u32::from(self.sfr_raw(tl)) + cycles;
                        *self.sfr_mut(tl) = value as u8;
                        value > 0xff
                    }
                }
            };
            if overflow {
                *self.sfr_mut(TCON) |= tf;
            }
        }
    }

    /// Executes one instruction; returns its machine cycles.
    fn step(&mut self, bus: &mut impl Mcs51Bus) -> u8 {
        let op = self.fetch();
        let cycles = CYCLES[usize::from(op)];
        match op {
            0x00 | 0xa5 => {}
            _ if op & 0x1f == 0x01 => {
                let low = self.fetch();
                self.pc = (self.pc & 0xf800) | (u16::from(op & 0xe0) << 3) | u16::from(low);
            }
            _ if op & 0x1f == 0x11 => {
                let low = self.fetch();
                self.push_pc();
                self.pc = (self.pc & 0xf800) | (u16::from(op & 0xe0) << 3) | u16::from(low);
            }
            0x02 => {
                let high = self.fetch();
                let low = self.fetch();
                self.pc = u16::from_be_bytes([high, low]);
            }
            0x12 => {
                let high = self.fetch();
                let low = self.fetch();
                self.push_pc();
                self.pc = u16::from_be_bytes([high, low]);
            }
            0x22 | 0x32 => {
                let high = self.pop();
                let low = self.pop();
                self.pc = u16::from_be_bytes([high, low]);
                if op == 0x32 {
                    if self.irq_active & 2 != 0 {
                        self.irq_active &= !2;
                    } else {
                        self.irq_active &= !1;
                    }
                    self.irq_blocked = true;
                }
            }
            0x03 => self.set_acc(self.acc().rotate_right(1)),
            0x13 => {
                let a = self.acc();
                let carry = self.carry();
                self.set_flag(CY, a & 1 != 0);
                self.set_acc((a >> 1) | (carry << 7));
            }
            0x23 => self.set_acc(self.acc().rotate_left(1)),
            0x33 => {
                let a = self.acc();
                let carry = self.carry();
                self.set_flag(CY, a & 0x80 != 0);
                self.set_acc((a << 1) | carry);
            }
            0x04 => self.set_acc(self.acc().wrapping_add(1)),
            0x14 => self.set_acc(self.acc().wrapping_sub(1)),
            0x05 | 0x15 => {
                let address = self.fetch();
                let value = self.read_latch(address, bus);
                let value = if op == 0x05 {
                    value.wrapping_add(1)
                } else {
                    value.wrapping_sub(1)
                };
                self.write_direct(address, value, bus);
            }
            0x06 | 0x07 | 0x16 | 0x17 => {
                let address = usize::from(self.indirect(op));
                self.iram[address] = if op < 0x10 {
                    self.iram[address].wrapping_add(1)
                } else {
                    self.iram[address].wrapping_sub(1)
                };
            }
            0x08..=0x0f => self.set_reg(op, self.reg(op).wrapping_add(1)),
            0x18..=0x1f => self.set_reg(op, self.reg(op).wrapping_sub(1)),
            0x10 | 0x20 | 0x30 => {
                let bit = self.fetch();
                let offset = self.fetch();
                let set = self.read_bit(bit, bus);
                let jump = if op == 0x30 { !set } else { set };
                if op == 0x10 && set {
                    self.write_bit(bit, false, bus);
                }
                if jump {
                    self.relative_jump(offset);
                }
            }
            0x40 | 0x50 | 0x60 | 0x70 | 0x80 => {
                let offset = self.fetch();
                let jump = match op {
                    0x40 => self.carry() != 0,
                    0x50 => self.carry() == 0,
                    0x60 => self.acc() == 0,
                    0x70 => self.acc() != 0,
                    _ => true,
                };
                if jump {
                    self.relative_jump(offset);
                }
            }
            0x24..=0x2f => {
                let value = self.alu_source(op, bus);
                self.add(value, 0);
            }
            0x34..=0x3f => {
                let value = self.alu_source(op, bus);
                let carry = self.carry();
                self.add(value, carry);
            }
            0x94..=0x9f => {
                let value = self.alu_source(op, bus);
                self.subb(value);
            }
            0x42 | 0x52 | 0x62 | 0x43 | 0x53 | 0x63 => {
                let address = self.fetch();
                let operand = if op & 1 == 0 {
                    self.acc()
                } else {
                    self.fetch()
                };
                let value = self.read_latch(address, bus);
                let value = match op & 0xf0 {
                    0x40 => value | operand,
                    0x50 => value & operand,
                    _ => value ^ operand,
                };
                self.write_direct(address, value, bus);
            }
            0x44..=0x4f => {
                let value = self.alu_source(op, bus);
                self.set_acc(self.acc() | value);
            }
            0x54..=0x5f => {
                let value = self.alu_source(op, bus);
                self.set_acc(self.acc() & value);
            }
            0x64..=0x6f => {
                let value = self.alu_source(op, bus);
                self.set_acc(self.acc() ^ value);
            }
            0x72 | 0x82 | 0xa0 | 0xb0 => {
                let bit = self.fetch();
                let value = self.read_bit(bit, bus);
                let carry = self.carry() != 0;
                let result = match op {
                    0x72 => carry | value,
                    0x82 => carry & value,
                    0xa0 => carry | !value,
                    _ => carry & !value,
                };
                self.set_flag(CY, result);
            }
            0x73 => self.pc = self.dptr().wrapping_add(u16::from(self.acc())),
            0x74 => {
                let value = self.fetch();
                self.set_acc(value);
            }
            0x75 => {
                let address = self.fetch();
                let value = self.fetch();
                self.write_direct(address, value, bus);
            }
            0x76 | 0x77 => {
                let value = self.fetch();
                let address = usize::from(self.indirect(op));
                self.iram[address] = value;
            }
            0x78..=0x7f => {
                let value = self.fetch();
                self.set_reg(op, value);
            }
            0x83 => self.set_acc(self.code(self.pc.wrapping_add(u16::from(self.acc())))),
            0x93 => self.set_acc(self.code(self.dptr().wrapping_add(u16::from(self.acc())))),
            0x84 => {
                let (a, b) = (self.acc(), self.sfr_raw(B));
                self.set_flag(CY, false);
                if let Some(quotient) = a.checked_div(b) {
                    self.set_acc(quotient);
                    *self.sfr_mut(B) = a % b;
                    self.set_flag(OV, false);
                } else {
                    self.set_flag(OV, true);
                }
            }
            0xa4 => {
                let product = u16::from(self.acc()) * u16::from(self.sfr_raw(B));
                self.set_acc(product as u8);
                *self.sfr_mut(B) = (product >> 8) as u8;
                self.set_flag(CY, false);
                self.set_flag(OV, product > 0xff);
            }
            0x85 => {
                let source = self.fetch();
                let destination = self.fetch();
                let value = self.read_direct(source, bus);
                self.write_direct(destination, value, bus);
            }
            0x86 | 0x87 => {
                let address = self.fetch();
                let value = self.iram[usize::from(self.indirect(op))];
                self.write_direct(address, value, bus);
            }
            0x88..=0x8f => {
                let address = self.fetch();
                let value = self.reg(op);
                self.write_direct(address, value, bus);
            }
            0x90 => {
                let high = self.fetch();
                let low = self.fetch();
                self.set_dptr(u16::from_be_bytes([high, low]));
            }
            0x92 => {
                let bit = self.fetch();
                let carry = self.carry() != 0;
                self.write_bit(bit, carry, bus);
            }
            0xa2 => {
                let bit = self.fetch();
                let value = self.read_bit(bit, bus);
                self.set_flag(CY, value);
            }
            0xa3 => self.set_dptr(self.dptr().wrapping_add(1)),
            0xa6 | 0xa7 => {
                let address = self.fetch();
                let value = self.read_direct(address, bus);
                let target = usize::from(self.indirect(op));
                self.iram[target] = value;
            }
            0xa8..=0xaf => {
                let address = self.fetch();
                let value = self.read_direct(address, bus);
                self.set_reg(op, value);
            }
            0xb2 => {
                let bit = self.fetch();
                let (address, mask) = Self::bit_location(bit);
                let value = self.read_latch(address, bus) ^ mask;
                self.write_direct(address, value, bus);
            }
            0xb3 => {
                let carry = self.carry() == 0;
                self.set_flag(CY, carry);
            }
            0xc2 | 0xd2 => {
                let bit = self.fetch();
                self.write_bit(bit, op == 0xd2, bus);
            }
            0xc3 => self.set_flag(CY, false),
            0xd3 => self.set_flag(CY, true),
            0xb4..=0xbf => {
                let (left, right) = match op {
                    0xb4 => (self.acc(), self.fetch()),
                    0xb5 => {
                        let address = self.fetch();
                        (self.acc(), self.read_direct(address, bus))
                    }
                    0xb6 | 0xb7 => (self.iram[usize::from(self.indirect(op))], self.fetch()),
                    _ => (self.reg(op), self.fetch()),
                };
                let offset = self.fetch();
                self.set_flag(CY, left < right);
                if left != right {
                    self.relative_jump(offset);
                }
            }
            0xc0 => {
                let address = self.fetch();
                let value = self.read_direct(address, bus);
                self.push(value);
            }
            0xd0 => {
                let address = self.fetch();
                let value = self.pop();
                self.write_direct(address, value, bus);
            }
            0xc4 => self.set_acc(self.acc().rotate_left(4)),
            0xc5 => {
                let address = self.fetch();
                let value = self.read_direct(address, bus);
                let a = self.acc();
                self.write_direct(address, a, bus);
                self.set_acc(value);
            }
            0xc6 | 0xc7 => {
                let address = usize::from(self.indirect(op));
                let value = self.iram[address];
                self.iram[address] = self.acc();
                self.set_acc(value);
            }
            0xc8..=0xcf => {
                let value = self.reg(op);
                self.set_reg(op, self.acc());
                self.set_acc(value);
            }
            0xd4 => {
                let mut value = u16::from(self.acc());
                if value & 0x0f > 9 || self.psw() & AC != 0 {
                    value += 6;
                    if value > 0xff {
                        self.set_flag(CY, true);
                    }
                }
                if (value >> 4) & 0x1f > 9 || self.carry() != 0 {
                    value += 0x60;
                    if value > 0xff {
                        self.set_flag(CY, true);
                    }
                }
                self.set_acc(value as u8);
            }
            0xd5 => {
                let address = self.fetch();
                let offset = self.fetch();
                let value = self.read_latch(address, bus).wrapping_sub(1);
                self.write_direct(address, value, bus);
                if value != 0 {
                    self.relative_jump(offset);
                }
            }
            0xd6 | 0xd7 => {
                let address = usize::from(self.indirect(op));
                let value = self.iram[address];
                let a = self.acc();
                self.iram[address] = (value & 0xf0) | (a & 0x0f);
                self.set_acc((a & 0xf0) | (value & 0x0f));
            }
            0xd8..=0xdf => {
                let offset = self.fetch();
                let value = self.reg(op).wrapping_sub(1);
                self.set_reg(op, value);
                if value != 0 {
                    self.relative_jump(offset);
                }
            }
            0xe0 => {
                let value = bus.movx_read(self.dptr());
                self.set_acc(value);
            }
            0xe2 | 0xe3 => {
                let address = u16::from_be_bytes([self.sfr_raw(P2), self.indirect(op)]);
                let value = bus.movx_read(address);
                self.set_acc(value);
            }
            0xf0 => bus.movx_write(self.dptr(), self.acc()),
            0xf2 | 0xf3 => {
                let address = u16::from_be_bytes([self.sfr_raw(P2), self.indirect(op)]);
                bus.movx_write(address, self.acc());
            }
            0xe4 => self.set_acc(0),
            0xf4 => self.set_acc(!self.acc()),
            0xe5 => {
                let address = self.fetch();
                let value = self.read_direct(address, bus);
                self.set_acc(value);
            }
            0xe6 | 0xe7 => self.set_acc(self.iram[usize::from(self.indirect(op))]),
            0xe8..=0xef => self.set_acc(self.reg(op)),
            0xf5 => {
                let address = self.fetch();
                let a = self.acc();
                self.write_direct(address, a, bus);
            }
            0xf6 | 0xf7 => {
                let address = usize::from(self.indirect(op));
                self.iram[address] = self.acc();
            }
            0xf8..=0xff => self.set_reg(op, self.acc()),
            _ => unreachable!("every MCS-51 opcode is decoded: {op:#04x}"),
        }
        cycles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct TestBus {
        xdata: Vec<u8>,
        ports: Vec<(usize, u8)>,
    }

    impl Mcs51Bus for TestBus {
        fn port_in(&mut self, _port: usize) -> u8 {
            0xff
        }
        fn port_out(&mut self, port: usize, value: u8) {
            self.ports.push((port, value));
        }
        fn movx_read(&mut self, address: u16) -> u8 {
            self.xdata[usize::from(address)]
        }
        fn movx_write(&mut self, address: u16, value: u8) {
            self.xdata[usize::from(address)] = value;
        }
    }

    fn run_program(program: &[u8], cycles: i64) -> (I8751, TestBus) {
        let mut rom = vec![0; 0x1000];
        rom[..program.len()].copy_from_slice(program);
        let mut mcu = I8751::new(rom);
        let mut bus = TestBus {
            xdata: vec![0; 0x1_0000],
            ports: Vec::new(),
        };
        mcu.run(cycles, &mut bus);
        (mcu, bus)
    }

    #[test]
    fn arithmetic_flags_follow_the_datasheet() {
        // MOV A,#0x99 ; ADD A,#0x01 ; DA A ; MOV R0,A ; MOV A,#0x10 ; CLR C ;
        // SUBB A,#0x20 ; MOV R1,A ; SJMP $
        let (mcu, _) = run_program(
            &[
                0x74, 0x99, 0x24, 0x01, 0xd4, 0xf8, 0x74, 0x10, 0xc3, 0x94, 0x20, 0xf9, 0x80, 0xfe,
            ],
            40,
        );
        assert_eq!(mcu.reg(0), 0x00);
        assert_eq!(mcu.reg(1), 0xf0);
        assert_ne!(mcu.psw() & CY, 0);
    }

    #[test]
    fn movx_loop_and_call_return() {
        // MOV DPTR,#0x1234 ; MOV R7,#3 ; loop: LCALL sub ; DJNZ R7,loop ; SJMP $
        // sub: MOVX A,@DPTR ; INC A ; MOVX @DPTR,A ; RET
        let program = [
            0x90, 0x12, 0x34, 0x7f, 0x03, 0x12, 0x00, 0x0c, 0xdf, 0xfb, 0x80, 0xfe, 0xe0, 0x04,
            0xf0, 0x22,
        ];
        let (_, bus) = run_program(&program, 100);
        assert_eq!(bus.xdata[0x1234], 3);
    }

    #[test]
    fn edge_triggered_int0_vectors_and_reti_returns() {
        // 0000: SJMP main ; 0003: INC R2 ; RETI
        // main (0010): SETB IT0 (0x88) ; MOV IE,#0x81 ; SJMP $
        let mut program = vec![0u8; 0x20];
        program[0..2].copy_from_slice(&[0x80, 0x0e]);
        program[3..5].copy_from_slice(&[0x0a, 0x32]);
        program[0x10..0x17].copy_from_slice(&[0xd2, 0x88, 0x75, 0xa8, 0x81, 0x80, 0xfe]);
        let mut rom = vec![0; 0x1000];
        rom[..program.len()].copy_from_slice(&program);
        let mut mcu = I8751::new(rom);
        let mut bus = TestBus {
            xdata: vec![0; 16],
            ports: Vec::new(),
        };
        mcu.run(20, &mut bus);
        mcu.set_int_line(0, true);
        mcu.run(20, &mut bus);
        mcu.set_int_line(0, false);
        mcu.run(20, &mut bus);
        mcu.set_int_line(0, true);
        mcu.run(20, &mut bus);
        assert_eq!(mcu.reg(2), 2);
        assert_eq!(mcu.irq_active, 0);
        assert_eq!(mcu.pc(), 0x15);
    }

    #[test]
    fn port_writes_reach_the_board() {
        // MOV P1,#0x5a ; ANL P1,#0x0f ; SJMP $
        let (_, bus) = run_program(&[0x75, 0x90, 0x5a, 0x53, 0x90, 0x0f, 0x80, 0xfe], 10);
        assert_eq!(&bus.ports[..2], &[(1, 0x5a), (1, 0x0a)]);
    }
}
