use std::{collections::HashMap, convert::Infallible};

use lgemu_z80::{InterruptMode, Z80Bus, Z80Cpu, Z80Prefix, Z80State, Z80StepKind};

struct FixtureBus {
    memory: Vec<u8>,
    inputs: HashMap<u16, u8>,
    outputs: Vec<(u16, u8)>,
    interrupt_vector: u8,
    acknowledge_count: usize,
}

impl Default for FixtureBus {
    fn default() -> Self {
        Self {
            memory: vec![0; 0x1_0000],
            inputs: HashMap::new(),
            outputs: Vec::new(),
            interrupt_vector: 0xFF,
            acknowledge_count: 0,
        }
    }
}

impl FixtureBus {
    fn with_program(program: &[u8]) -> Self {
        let mut bus = Self::default();
        bus.memory[..program.len()].copy_from_slice(program);
        bus
    }
}

impl Z80Bus for FixtureBus {
    type Error = Infallible;

    fn read_memory(&mut self, address: u16) -> Result<u8, Self::Error> {
        Ok(self.memory[usize::from(address)])
    }

    fn write_memory(&mut self, address: u16, value: u8) -> Result<(), Self::Error> {
        self.memory[usize::from(address)] = value;
        Ok(())
    }

    fn input_port(&mut self, port: u16) -> Result<u8, Self::Error> {
        Ok(self.inputs.get(&port).copied().unwrap_or(0xFF))
    }

    fn output_port(&mut self, port: u16, value: u8) -> Result<(), Self::Error> {
        self.outputs.push((port, value));
        Ok(())
    }

    fn acknowledge_interrupt(&mut self) -> Result<u8, Self::Error> {
        self.acknowledge_count += 1;
        Ok(self.interrupt_vector)
    }
}

struct OpcodeViewBus {
    opcode_memory: Vec<u8>,
    data_memory: Vec<u8>,
}

impl Z80Bus for OpcodeViewBus {
    type Error = Infallible;

    fn fetch_opcode(&mut self, address: u16) -> Result<u8, Self::Error> {
        Ok(self.opcode_memory[usize::from(address)])
    }

    fn read_memory(&mut self, address: u16) -> Result<u8, Self::Error> {
        Ok(self.data_memory[usize::from(address)])
    }

    fn write_memory(&mut self, address: u16, value: u8) -> Result<(), Self::Error> {
        self.data_memory[usize::from(address)] = value;
        Ok(())
    }

    fn input_port(&mut self, _port: u16) -> Result<u8, Self::Error> {
        Ok(0xff)
    }

    fn output_port(&mut self, _port: u16, _value: u8) -> Result<(), Self::Error> {
        Ok(())
    }

    fn acknowledge_interrupt(&mut self) -> Result<u8, Self::Error> {
        Ok(0xff)
    }
}

#[test]
fn executes_audio_firmware_shaped_base_fixture_with_exact_t_states() {
    let program = [
        0xF3, // DI
        0x31, 0x00, 0xFF, // LD SP,FF00h
        0x3E, 0x10, // LD A,10h
        0x32, 0x00, 0x80, // LD (8000h),A
        0x21, 0x00, 0x40, // LD HL,4000h
        0x06, 0x03, // LD B,3
        0x86, // loop: ADD A,(HL)
        0x23, // INC HL
        0x10, 0xFC, // DJNZ loop
        0xD3, 0x34, // OUT (34h),A
        0x76, // HALT
    ];
    let mut bus = FixtureBus::with_program(&program);
    bus.memory[0x4000..0x4003].copy_from_slice(&[1, 2, 3]);
    let mut cpu = Z80Cpu::new();
    let expected_t_states = [4, 10, 7, 13, 10, 7, 7, 6, 13, 7, 6, 13, 7, 6, 8, 11, 4];

    let mut total = 0;
    for expected in expected_t_states {
        let step = cpu.step(&mut bus).unwrap();
        assert_eq!(step.t_states, expected);
        total += step.t_states;
    }

    assert_eq!(total, 139);
    assert_eq!(cpu.state().registers.a, 0x16);
    assert_eq!(cpu.state().registers.b, 0);
    assert_eq!(cpu.state().registers.hl(), 0x4003);
    assert_eq!(bus.memory[0x8000], 0x10);
    assert_eq!(bus.outputs, vec![(0x1634, 0x16)]);
    assert!(cpu.state().halted);

    let halt_refresh = cpu.step(&mut bus).unwrap();
    assert_eq!(halt_refresh.t_states, 4);
    assert_eq!(halt_refresh.kind, Z80StepKind::HaltCycle);
}

#[test]
fn opcode_fetch_and_immediate_operand_use_distinct_bus_views() {
    let mut opcode_memory = vec![0; 0x1_0000];
    let mut data_memory = vec![0; 0x1_0000];
    // LD A,n must read the opcode through the opcode view, but n through the
    // ordinary data view. This is the hardware distinction Kabuki boards need.
    opcode_memory[0] = 0x3e;
    data_memory[0] = 0x00;
    data_memory[1] = 0x5a;
    let mut bus = OpcodeViewBus {
        opcode_memory,
        data_memory,
    };
    let mut cpu = Z80Cpu::new();

    let step = cpu.step(&mut bus).unwrap();

    assert_eq!(step.t_states, 7);
    assert_eq!(cpu.state().registers.a, 0x5a);
    assert_eq!(cpu.state().pc, 2);
}

#[test]
fn executes_documented_cb_operations_and_preserves_bit_test_carry() {
    let program = [
        0x3E, 0x81, // LD A,81h
        0xCB, 0x07, // RLC A
        0xCB, 0x7F, // BIT 7,A
        0xCB, 0x87, // RES 0,A
        0xCB, 0xC7, // SET 0,A
    ];
    let mut bus = FixtureBus::with_program(&program);
    let mut cpu = Z80Cpu::new();

    cpu.step(&mut bus).unwrap();
    let rotate = cpu.step(&mut bus).unwrap();
    assert_eq!(rotate.t_states, 8);
    assert_eq!(cpu.state().registers.a, 0x03);
    assert_eq!(cpu.state().registers.f, 0x05);

    let bit = cpu.step(&mut bus).unwrap();
    assert_eq!(bit.t_states, 8);
    assert_eq!(cpu.state().registers.f, 0x55);
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.state().registers.a, 0x02);
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.state().registers.a, 0x03);
}

#[test]
fn executes_ed_port_arithmetic_and_interrupt_mode_fixture() {
    let program = [
        0x01, 0x34, 0x12, // LD BC,1234h
        0x3E, 0x5A, // LD A,5Ah
        0xED, 0x79, // OUT (C),A
        0xED, 0x40, // IN B,(C)
        0xED, 0x44, // NEG
        0xED, 0x46, // IM 0
        0xED, 0x56, // IM 1
        0xED, 0x5E, // IM 2
    ];
    let mut bus = FixtureBus::with_program(&program);
    bus.inputs.insert(0x1234, 0x80);
    let mut cpu = Z80Cpu::new();

    for expected in [10, 7, 12, 12, 8, 8, 8, 8] {
        assert_eq!(cpu.step(&mut bus).unwrap().t_states, expected);
    }

    assert_eq!(bus.outputs, vec![(0x1234, 0x5A)]);
    assert_eq!(cpu.state().registers.b, 0x80);
    assert_eq!(cpu.state().registers.a, 0xA6);
    assert_eq!(cpu.state().interrupt_mode, InterruptMode::Mode2);
}

#[test]
fn executes_ix_iy_and_documented_indexed_cb_memory_forms() {
    let program = [
        0xDD, 0x21, 0x00, 0x10, // LD IX,1000h
        0xDD, 0x36, 0xFE, 0x55, // LD (IX-2),55h
        0xDD, 0x46, 0xFE, // LD B,(IX-2)
        0xDD, 0xCB, 0xFE, 0x46, // BIT 0,(IX-2)
        0xDD, 0xCB, 0xFE, 0x86, // RES 0,(IX-2)
        0xFD, 0x21, 0x00, 0x20, // LD IY,2000h
        0xFD, 0x36, 0x01, 0xAA, // LD (IY+1),AAh
        0xFD, 0x7E, 0x01, // LD A,(IY+1)
    ];
    let mut bus = FixtureBus::with_program(&program);
    let mut cpu = Z80Cpu::new();
    let expected = [14, 19, 19, 20, 23, 14, 19, 19];

    for expected_t_states in expected {
        assert_eq!(cpu.step(&mut bus).unwrap().t_states, expected_t_states);
    }

    assert_eq!(cpu.state().ix, 0x1000);
    assert_eq!(cpu.state().iy, 0x2000);
    assert_eq!(cpu.state().registers.b, 0x55);
    assert_eq!(bus.memory[0x0FFE], 0x54);
    assert_eq!(bus.memory[0x2001], 0xAA);
    assert_eq!(cpu.state().registers.a, 0xAA);
}

#[test]
fn repeating_block_instruction_is_bounded_to_one_transfer_per_step() {
    let mut bus = FixtureBus::with_program(&[0xED, 0xB0]); // LDIR
    bus.memory[0x4000..0x4002].copy_from_slice(&[0x12, 0x34]);
    let mut cpu = Z80Cpu::new();
    cpu.state_mut().registers.set_hl(0x4000);
    cpu.state_mut().registers.set_de(0x5000);
    cpu.state_mut().registers.set_bc(2);

    let first = cpu.step(&mut bus).unwrap();
    assert_eq!(first.t_states, 21);
    assert_eq!(first.pc_after, 0);
    assert_eq!(bus.memory[0x5000], 0x12);
    assert_eq!(bus.memory[0x5001], 0);

    let second = cpu.step(&mut bus).unwrap();
    assert_eq!(second.t_states, 16);
    assert_eq!(second.pc_after, 2);
    assert_eq!(&bus.memory[0x5000..0x5002], &[0x12, 0x34]);
    assert_eq!(cpu.state().registers.bc(), 0);
}

#[test]
fn ei_inhibits_one_instruction_then_services_mode_one_interrupt() {
    let mut bus = FixtureBus::with_program(&[0xFB, 0x00, 0x76]); // EI; NOP; HALT
    bus.interrupt_vector = 0xCF;
    let mut cpu = Z80Cpu::new();
    cpu.state_mut().sp = 0xFFFE;
    cpu.request_maskable_interrupt();

    assert_eq!(cpu.step(&mut bus).unwrap().t_states, 4);
    let inhibited = cpu.step(&mut bus).unwrap();
    assert_eq!(inhibited.pc_after, 2);
    assert_eq!(
        inhibited.kind,
        Z80StepKind::Instruction {
            prefix: Z80Prefix::None,
            opcode: 0x00,
        }
    );

    cpu.state_mut().interrupt_mode = InterruptMode::Mode1;
    let interrupt = cpu.step(&mut bus).unwrap();
    assert_eq!(interrupt.t_states, 13);
    assert_eq!(interrupt.pc_after, 0x0038);
    assert_eq!(bus.acknowledge_count, 1);
    assert_eq!(cpu.state().sp, 0xFFFC);
    assert_eq!(&bus.memory[0xFFFC..0xFFFE], &[0x02, 0x00]);
}

#[test]
fn mode_two_interrupt_uses_bus_vector_and_vector_table() {
    let mut bus = FixtureBus {
        interrupt_vector: 0xAA,
        ..FixtureBus::default()
    };
    bus.memory[0x20AA..0x20AC].copy_from_slice(&[0x34, 0x12]);
    let mut cpu = Z80Cpu::new();
    cpu.state_mut().i = 0x20;
    cpu.state_mut().sp = 0x9000;
    cpu.state_mut().iff1 = true;
    cpu.state_mut().iff2 = true;
    cpu.state_mut().interrupt_mode = InterruptMode::Mode2;
    cpu.request_maskable_interrupt();

    let step = cpu.step(&mut bus).unwrap();
    assert_eq!(step.t_states, 19);
    assert_eq!(step.pc_after, 0x1234);
    assert_eq!(bus.acknowledge_count, 1);
}

#[test]
fn architectural_state_round_trips_through_serde() {
    let mut cpu = Z80Cpu::new();
    cpu.state_mut().registers.set_af(0x1234);
    cpu.state_mut().alternate_registers.set_bc(0x5678);
    cpu.state_mut().ix = 0x9ABC;
    cpu.state_mut().interrupt_mode = InterruptMode::Mode2;
    cpu.request_non_maskable_interrupt();

    let encoded = serde_json::to_string(cpu.state()).unwrap();
    let decoded: Z80State = serde_json::from_str(&encoded).unwrap();
    assert_eq!(&decoded, cpu.state());
    assert_eq!(Z80Cpu::from_state(decoded), cpu);
}
