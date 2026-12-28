//! Undocumented Z80 encodings execute as on NMOS silicon instead of faulting:
//! arcade sound drivers (CPS, Neo Geo, System 16) rely on several of them.

use std::convert::Infallible;

use lgemu_z80::{Z80Bus, Z80Cpu, Z80Error};

struct Bus {
    memory: Vec<u8>,
    outputs: Vec<(u16, u8)>,
}

impl Bus {
    fn with_program(program: &[u8]) -> Self {
        let mut memory = vec![0; 0x1_0000];
        memory[..program.len()].copy_from_slice(program);
        Self {
            memory,
            outputs: Vec::new(),
        }
    }
}

impl Z80Bus for Bus {
    type Error = Infallible;

    fn read_memory(&mut self, address: u16) -> Result<u8, Self::Error> {
        Ok(self.memory[usize::from(address)])
    }

    fn write_memory(&mut self, address: u16, value: u8) -> Result<(), Self::Error> {
        self.memory[usize::from(address)] = value;
        Ok(())
    }

    fn input_port(&mut self, _port: u16) -> Result<u8, Self::Error> {
        Ok(0xff)
    }

    fn output_port(&mut self, port: u16, value: u8) -> Result<(), Self::Error> {
        self.outputs.push((port, value));
        Ok(())
    }

    fn acknowledge_interrupt(&mut self) -> Result<u8, Self::Error> {
        Ok(0xff)
    }
}

fn run(program: &[u8], setup: impl FnOnce(&mut Z80Cpu)) -> (Z80Cpu, Bus, u16) {
    let mut bus = Bus::with_program(program);
    let mut cpu = Z80Cpu::new();
    cpu.state_mut().sp = 0x8000;
    setup(&mut cpu);
    let step = cpu.step(&mut bus).unwrap();
    (cpu, bus, step.t_states)
}

#[test]
fn every_encoding_under_every_prefix_executes() {
    let prefixes: [&[u8]; 7] = [
        &[],
        &[0xcb],
        &[0xed],
        &[0xdd],
        &[0xfd],
        &[0xdd, 0xcb, 0x01],
        &[0xfd, 0xcb, 0x01],
    ];
    for prefix in prefixes {
        for opcode in 0..=0xffu8 {
            let mut program = prefix.to_vec();
            program.push(opcode);
            program.extend_from_slice(&[0x00, 0x00, 0x00]);
            let mut bus = Bus::with_program(&program);
            let mut cpu = Z80Cpu::new();
            cpu.state_mut().sp = 0x8000;
            match cpu.step(&mut bus) {
                Ok(step) => assert!(step.t_states >= 4, "{prefix:02x?} {opcode:02x}"),
                Err(Z80Error::UnsupportedOpcode { .. }) => {
                    panic!("{prefix:02x?} {opcode:02x} is reported unsupported")
                }
                Err(other) => panic!("{prefix:02x?} {opcode:02x}: {other}"),
            }
        }
    }
}

#[test]
fn sll_shifts_left_and_sets_bit_zero() {
    let (cpu, _, t_states) = run(&[0xcb, 0x37], |cpu| cpu.state_mut().registers.a = 0x81);
    assert_eq!(cpu.state().registers.a, 0x03);
    assert_eq!(cpu.state().registers.f & 0x01, 0x01, "carry from bit 7");
    assert_eq!(t_states, 8);
}

#[test]
fn index_halves_replace_h_and_l_without_touching_hl() {
    let (cpu, _, t_states) = run(&[0xdd, 0x24], |cpu| {
        cpu.state_mut().ix = 0x12ff;
        cpu.state_mut().registers.set_hl(0xabcd);
    });
    assert_eq!(cpu.state().ix, 0x13ff);
    assert_eq!(cpu.state().registers.hl(), 0xabcd);
    assert_eq!(t_states, 8);

    let (cpu, _, _) = run(&[0xfd, 0x7d], |cpu| cpu.state_mut().iy = 0x1234);
    assert_eq!(cpu.state().registers.a, 0x34);

    let (cpu, _, t_states) = run(&[0xdd, 0x26, 0x5a], |cpu| cpu.state_mut().ix = 0x0011);
    assert_eq!(cpu.state().ix, 0x5a11);
    assert_eq!(t_states, 11);
}

#[test]
fn index_prefix_on_plain_opcode_is_a_four_state_prefix() {
    let (cpu, _, t_states) = run(&[0xdd, 0x00], |_| {});
    assert_eq!(cpu.state().pc, 2);
    assert_eq!(t_states, 8);

    let (cpu, _, _) = run(&[0xdd, 0xeb], |cpu| {
        cpu.state_mut().registers.set_de(0x1111);
        cpu.state_mut().registers.set_hl(0x2222);
        cpu.state_mut().ix = 0x3333;
    });
    assert_eq!(
        cpu.state().registers.de(),
        0x2222,
        "EX DE,HL ignores the prefix"
    );
    assert_eq!(cpu.state().ix, 0x3333);
}

#[test]
fn chained_prefixes_execute_the_last_one() {
    let mut bus = Bus::with_program(&[0xdd, 0xfd, 0x21, 0x34, 0x12]);
    let mut cpu = Z80Cpu::new();
    cpu.state_mut().ix = 0x5555;
    let first = cpu.step(&mut bus).unwrap();
    assert_eq!((first.t_states, cpu.state().pc), (4, 1));
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.state().iy, 0x1234);
    assert_eq!(
        cpu.state().ix,
        0x5555,
        "only the last prefix selects a register"
    );
}

#[test]
fn indexed_bit_operations_copy_their_result_to_the_register_field() {
    let mut bus = Bus::with_program(&[0xdd, 0xcb, 0x05, 0x00]);
    bus.memory[0x4005] = 0x80;
    let mut cpu = Z80Cpu::new();
    cpu.state_mut().ix = 0x4000;
    let step = cpu.step(&mut bus).unwrap();
    assert_eq!(step.t_states, 23);
    assert_eq!(bus.memory[0x4005], 0x01, "RLC (IX+5)");
    assert_eq!(cpu.state().registers.b, 0x01, "result copied to B");

    let mut bus = Bus::with_program(&[0xfd, 0xcb, 0xff, 0xc7]);
    bus.memory[0x3fff] = 0x00;
    let mut cpu = Z80Cpu::new();
    cpu.state_mut().iy = 0x4000;
    cpu.step(&mut bus).unwrap();
    assert_eq!(bus.memory[0x3fff], 0x01, "SET 0,(IY-1)");
    assert_eq!(cpu.state().registers.a, 0x01);
}

#[test]
fn ed_mirrors_and_holes_follow_nmos_behaviour() {
    let (cpu, _, _) = run(&[0xed, 0x54], |cpu| cpu.state_mut().registers.a = 1);
    assert_eq!(cpu.state().registers.a, 0xff, "ED 54 mirrors NEG");

    let (cpu, bus, t_states) = run(&[0xed, 0x71], |cpu| {
        cpu.state_mut().registers.set_bc(0x1234)
    });
    assert_eq!(bus.outputs, vec![(0x1234, 0)]);
    assert_eq!(t_states, 12);
    let _ = cpu;

    let (cpu, _, t_states) = run(&[0xed, 0x77], |_| {});
    assert_eq!(
        (cpu.state().pc, t_states),
        (2, 8),
        "undefined ED is an 8 T-state NOP"
    );
}
