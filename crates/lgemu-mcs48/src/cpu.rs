use crate::bus::{Mcs48Bus, Mcs48Port};

mod opcodes;

const C_FLAG: u8 = 0x80;
const AC_FLAG: u8 = 0x40;
const F0_FLAG: u8 = 0x20;
const BS_FLAG: u8 = 0x10;
/// PSW bit 3 has no storage and always reads back as 1.
const PSW_BIT3: u8 = 0x08;
const SP_MASK: u8 = 0x07;
/// The eight-level stack occupies data RAM 8-23, two bytes per level.
const STACK_BASE: u8 = 8;
/// Register bank 1 (`SEL RB1`) is data RAM 24-31.
const BANK1_BASE: u8 = 24;
/// The program counter increments within its 2 KiB bank; A11 is kept.
const PC_BANK_OFFSET_MASK: u16 = 0x7ff;
const PC_A11: u16 = 0x800;
const PC_PAGE_MASK: u16 = 0xf00;
const EXTERNAL_INTERRUPT_VECTOR: u16 = 0x003;
const TIMER_INTERRUPT_VECTOR: u16 = 0x007;
/// Interrupt entry is an implied two-cycle `CALL`.
const INTERRUPT_ENTRY_CYCLES: u8 = 2;
/// The timer prescaler divides machine cycles by 32.
const PRESCALER_SHIFT: u8 = 5;
const PRESCALER_MASK: u8 = 0x1f;

/// Machine cycles per opcode (MCS-48 User's Manual instruction summary).
const OPCODE_CYCLES: [u8; 256] = {
    let mut table = [1_u8; 256];
    let mut opcode = 0;
    while opcode < 256 {
        table[opcode] = opcode_cycles(opcode as u8);
        opcode += 1;
    }
    table
};

const fn opcode_cycles(opcode: u8) -> u8 {
    match opcode {
        // JMP / CALL (x4), JB (x12).
        _ if opcode & 0x0f == 0x04 || opcode & 0x1f == 0x12 => 2,
        // Immediate operands, port/BUS/expander transfers, MOVX, MOVP, returns
        // and conditional jumps.
        0x02
        | 0x03
        | 0x08..=0x0a
        | 0x0c..=0x0f
        | 0x13
        | 0x16
        | 0x23
        | 0x26
        | 0x36
        | 0x39
        | 0x3a
        | 0x3c..=0x3f
        | 0x43
        | 0x46
        | 0x53
        | 0x56
        | 0x76
        | 0x80
        | 0x81
        | 0x83
        | 0x86
        | 0x88..=0x8a
        | 0x8c..=0x8f
        | 0x90
        | 0x91
        | 0x93
        | 0x96
        | 0x98..=0x9a
        | 0x9c..=0x9f
        | 0xa3
        | 0xb0
        | 0xb1
        | 0xb3
        | 0xb6
        | 0xb8..=0xbf
        | 0xc6
        | 0xd3
        | 0xe3
        | 0xe6
        | 0xe8..=0xef
        | 0xf6 => 2,
        _ => 1,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum TimeCount {
    Stopped,
    /// `STRT T`: counts machine cycles through the /32 prescaler.
    Timer,
    /// `STRT CNT`: counts T1 high-to-low transitions.
    Counter,
}

/// 8243 expander instruction codes driven on P20-P23 with the port number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExpanderOp {
    Read = 0,
    Write = 1,
    Or = 2,
    And = 3,
}

/// MCS-48 CPU state: accumulator, PC, PSW, flags, timer, ports and data RAM.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Mcs48Cpu {
    a: u8,
    pc: u16,
    /// PSW without bit 3: CY, AC, F0, BS and the stack pointer.
    psw: u8,
    f1: bool,
    /// `SEL MB0/MB1`: A11 applied by the next `JMP`/`CALL`.
    a11: u16,
    p1: u8,
    p2: u8,
    timer: u8,
    prescaler: u8,
    time_count: TimeCount,
    t1_history: u8,
    timer_flag: bool,
    timer_overflow: bool,
    timer_irq_enabled: bool,
    external_irq_enabled: bool,
    irq_in_progress: bool,
    /// The last instruction was a `JNI` that saw `/INT` released.
    irq_polled: bool,
    irq_line: bool,
    prev_pc: u16,
    #[serde(deserialize_with = "langameos_codec::serde_bounded::vec::<_, u8, 256>")]
    ram: Vec<u8>,
}

impl Mcs48Cpu {
    /// A CPU in its reset state with `ram_bytes` of internal data RAM
    /// (64 for the 8048/uPD7751, 128 for the 8049, 256 for the 8050).
    pub fn new(ram_bytes: usize) -> Self {
        assert!(
            matches!(ram_bytes, 64 | 128 | 256),
            "MCS-48 data RAM is 64, 128 or 256 bytes"
        );
        Self {
            a: 0,
            pc: 0,
            psw: 0,
            f1: false,
            a11: 0,
            p1: 0xff,
            p2: 0xff,
            timer: 0,
            prescaler: 0,
            time_count: TimeCount::Stopped,
            t1_history: 0,
            timer_flag: false,
            timer_overflow: false,
            timer_irq_enabled: false,
            external_irq_enabled: false,
            irq_in_progress: false,
            irq_polled: false,
            irq_line: false,
            prev_pc: 0,
            ram: vec![0; ram_bytes],
        }
    }

    /// `RESET` pin: PC 0, bank 0, MB0, F1 clear, interrupts and the timer
    /// stopped, ports 1 and 2 back to input mode (latches 0xff). The carry and
    /// auxiliary carry, the accumulator, the timer value and RAM are kept.
    pub fn reset<B: Mcs48Bus>(&mut self, bus: &mut B) {
        self.pc = 0;
        self.psw &= C_FLAG | AC_FLAG;
        self.f1 = false;
        self.a11 = 0;
        self.timer_irq_enabled = false;
        self.external_irq_enabled = false;
        self.time_count = TimeCount::Stopped;
        self.timer_flag = false;
        self.timer_overflow = false;
        self.irq_in_progress = false;
        self.irq_polled = false;
        self.p1 = 0xff;
        self.p2 = 0xff;
        bus.write_port(Mcs48Port::P1, self.p1);
        bus.write_port(Mcs48Port::P2, self.p2);
    }

    /// Level of the active-low `/INT` input (`true` = asserted).
    pub fn set_irq_line(&mut self, asserted: bool) {
        self.irq_line = asserted;
    }

    pub fn a(&self) -> u8 {
        self.a
    }

    pub fn pc(&self) -> u16 {
        self.pc
    }

    /// PSW as `MOV A,PSW` reads it (bit 3 set).
    pub fn psw(&self) -> u8 {
        self.psw | PSW_BIT3
    }

    pub fn port_latch(&self, port: Mcs48Port) -> u8 {
        match port {
            Mcs48Port::P1 => self.p1,
            Mcs48Port::P2 => self.p2,
        }
    }

    pub fn timer(&self) -> u8 {
        self.timer
    }

    pub fn ram(&self) -> &[u8] {
        &self.ram
    }

    /// Takes a pending interrupt (external before timer), then executes one
    /// instruction. Returns the machine cycles consumed.
    pub fn step<B: Mcs48Bus>(&mut self, bus: &mut B) -> u32 {
        let entry = self.take_interrupt(bus);
        self.irq_polled = false;
        self.prev_pc = self.pc;
        let opcode = self.fetch(bus);
        let cycles = OPCODE_CYCLES[usize::from(opcode)];
        self.burn(cycles, bus);
        self.execute(opcode, bus);
        u32::from(entry + cycles)
    }

    fn take_interrupt<B: Mcs48Bus>(&mut self, bus: &mut B) -> u8 {
        if self.irq_in_progress {
            return 0;
        }
        if self.irq_line && self.external_irq_enabled {
            self.burn(INTERRUPT_ENTRY_CYCLES, bus);
            self.irq_in_progress = true;
            if self.irq_polled {
                // A `JNI` saw the line released as it asserted: the branch is
                // taken before the interrupt is serviced.
                self.pc = next_pc(self.prev_pc);
                self.conditional_jump(true, bus);
            }
            self.call(EXTERNAL_INTERRUPT_VECTOR);
            INTERRUPT_ENTRY_CYCLES
        } else if self.timer_overflow && self.timer_irq_enabled {
            self.burn(INTERRUPT_ENTRY_CYCLES, bus);
            self.irq_in_progress = true;
            self.call(TIMER_INTERRUPT_VECTOR);
            self.timer_overflow = false;
            INTERRUPT_ENTRY_CYCLES
        } else {
            0
        }
    }

    /// Advances the timer or event counter by `cycles` machine cycles.
    fn burn<B: Mcs48Bus>(&mut self, cycles: u8, bus: &mut B) {
        let overflow = match self.time_count {
            TimeCount::Stopped => false,
            TimeCount::Timer => {
                let old = self.timer;
                self.prescaler += cycles;
                self.timer = self.timer.wrapping_add(self.prescaler >> PRESCALER_SHIFT);
                self.prescaler &= PRESCALER_MASK;
                self.timer < old
            }
            TimeCount::Counter => {
                let mut overflow = false;
                for _ in 0..cycles {
                    self.t1_history = (self.t1_history << 1) | u8::from(bus.read_test(1));
                    if self.t1_history & 0x03 == 0x02 {
                        self.timer = self.timer.wrapping_add(1);
                        overflow |= self.timer == 0;
                    }
                }
                overflow
            }
        };
        if overflow {
            self.timer_flag = true;
            // An overflow while the timer interrupt is disabled is not latched.
            if self.timer_irq_enabled {
                self.timer_overflow = true;
            }
        }
    }

    fn fetch<B: Mcs48Bus>(&mut self, bus: &mut B) -> u8 {
        let value = bus.read_program(self.pc);
        self.pc = next_pc(self.pc);
        value
    }

    fn ram_index(&self, address: u8) -> usize {
        usize::from(address) & (self.ram.len() - 1)
    }

    fn read_ram(&self, address: u8) -> u8 {
        self.ram[self.ram_index(address)]
    }

    fn write_ram(&mut self, address: u8, value: u8) {
        let index = self.ram_index(address);
        self.ram[index] = value;
    }

    fn register_address(&self, register: u8) -> u8 {
        let base = if self.psw & BS_FLAG != 0 {
            BANK1_BASE
        } else {
            0
        };
        base + (register & 0x07)
    }

    fn register(&self, register: u8) -> u8 {
        self.read_ram(self.register_address(register))
    }

    fn set_register(&mut self, register: u8, value: u8) {
        self.write_ram(self.register_address(register), value);
    }

    /// Data RAM address held in R0/R1 (`@Ri`).
    fn indirect(&self, opcode: u8) -> u8 {
        self.register(opcode & 0x01)
    }

    fn add(&mut self, value: u8, carry_in: bool) {
        let carry = u16::from(carry_in);
        let sum = u16::from(self.a) + u16::from(value) + carry;
        let nibble = u16::from(self.a & 0x0f) + u16::from(value & 0x0f) + carry;
        self.psw &= !(C_FLAG | AC_FLAG);
        if sum > 0xff {
            self.psw |= C_FLAG;
        }
        if nibble > 0x0f {
            self.psw |= AC_FLAG;
        }
        self.a = sum as u8;
    }

    fn carry(&self) -> bool {
        self.psw & C_FLAG != 0
    }

    fn push_pc_psw(&mut self) {
        let sp = self.psw & SP_MASK;
        self.write_ram(STACK_BASE + 2 * sp, self.pc as u8);
        let high = ((self.pc >> 8) as u8 & 0x0f) | (self.psw & 0xf0);
        self.write_ram(STACK_BASE + 2 * sp + 1, high);
        self.psw = (self.psw & 0xf0) | ((sp + 1) & SP_MASK);
    }

    /// Pops a return address; `restore_psw` (`RETR`) also restores PSW bits 7-4.
    fn pop_pc(&mut self, restore_psw: bool) {
        let sp = self.psw.wrapping_sub(1) & SP_MASK;
        let low = self.read_ram(STACK_BASE + 2 * sp);
        let high = self.read_ram(STACK_BASE + 2 * sp + 1);
        let upper_psw = if restore_psw {
            high & 0xf0
        } else {
            self.psw & 0xf0
        };
        self.psw = upper_psw | sp;
        let mask = if self.irq_in_progress {
            PC_BANK_OFFSET_MASK
        } else {
            0xfff
        };
        self.pc = (u16::from(high & 0x0f) << 8 | u16::from(low)) & mask;
    }

    fn jump(&mut self, address: u16) {
        // Inside an interrupt routine A11 is forced low.
        let a11 = if self.irq_in_progress { 0 } else { self.a11 };
        self.pc = address | a11;
    }

    fn call(&mut self, address: u16) {
        self.push_pc_psw();
        self.jump(address);
    }

    /// Conditional jumps stay in the page of their operand byte.
    fn conditional_jump<B: Mcs48Bus>(&mut self, taken: bool, bus: &mut B) {
        let page = self.pc & PC_PAGE_MASK;
        let offset = self.fetch(bus);
        if taken {
            self.pc = page | u16::from(offset);
        }
    }
}

fn next_pc(pc: u16) -> u16 {
    ((pc + 1) & PC_BANK_OFFSET_MASK) | (pc & PC_A11)
}

impl Mcs48Cpu {
    /// Checks a decoded MCU state against this board's physical RAM size.
    /// The owner must separately bind program ROM and external bus devices.
    pub fn validate_state(&self, candidate: &Self) -> Result<(), String> {
        if !matches!(candidate.ram.len(), 64 | 128 | 256) || candidate.ram.len() != self.ram.len() {
            return Err("MCS-48 state data RAM size mismatch".into());
        }
        if candidate.pc > 0xfff
            || candidate.prev_pc > 0xfff
            || !matches!(candidate.a11, 0 | PC_A11)
            || candidate.psw & PSW_BIT3 != 0
            || candidate.prescaler > PRESCALER_MASK
        {
            return Err("MCS-48 state has invalid PC, bank, PSW or timer prescaler".into());
        }
        // T1 history deliberately retains eight samples; only its last two
        // bits are used to detect an edge, so every u8 value is valid.
        Ok(())
    }
}
