use crate::{I8243, Mcs48Bus, Mcs48Cpu, Mcs48Port};

/// Program memory, port pins, T0/T1 and an 8243 on P2/PROG.
#[derive(Clone)]
struct TestBus {
    program: Vec<u8>,
    p1_pins: u8,
    p2_pins: u8,
    t1: bool,
    port_writes: Vec<(Mcs48Port, u8)>,
    prog_levels: Vec<bool>,
    bus: u8,
    expander: I8243,
}

impl TestBus {
    fn new(code: &[(u16, &[u8])]) -> Self {
        let mut program = vec![0_u8; 0x1000];
        for (address, bytes) in code {
            let start = usize::from(*address);
            program[start..start + bytes.len()].copy_from_slice(bytes);
        }
        Self {
            program,
            p1_pins: 0xff,
            p2_pins: 0xff,
            t1: false,
            port_writes: Vec::new(),
            prog_levels: Vec::new(),
            bus: 0,
            expander: I8243::default(),
        }
    }
}

impl Mcs48Bus for TestBus {
    fn read_program(&mut self, address: u16) -> u8 {
        self.program[usize::from(address & 0xfff)]
    }

    fn read_bus(&mut self) -> u8 {
        self.bus
    }

    fn write_bus(&mut self, value: u8) {
        self.bus = value;
    }

    fn read_port(&mut self, port: Mcs48Port) -> u8 {
        match port {
            Mcs48Port::P1 => self.p1_pins,
            Mcs48Port::P2 => (self.p2_pins & 0xf0) | self.expander.p2_r(),
        }
    }

    fn write_port(&mut self, port: Mcs48Port, value: u8) {
        self.port_writes.push((port, value));
        if port == Mcs48Port::P2 {
            self.expander.p2_w(value);
        }
    }

    fn read_test(&mut self, line: u8) -> bool {
        line == 1 && self.t1
    }

    fn write_prog(&mut self, high: bool) {
        self.prog_levels.push(high);
        self.expander.prog_w(high);
    }
}

fn run(cpu: &mut Mcs48Cpu, bus: &mut TestBus, steps: usize) -> u32 {
    (0..steps).map(|_| cpu.step(bus)).sum()
}

#[test]
fn immediate_add_and_decimal_adjust_set_carry() {
    // MOV A,#99h ; ADD A,#01h ; DA A
    let mut bus = TestBus::new(&[(0, &[0x23, 0x99, 0x03, 0x01, 0x57])]);
    let mut cpu = Mcs48Cpu::new(64);
    assert_eq!(run(&mut cpu, &mut bus, 2), 4);
    assert_eq!((cpu.a(), cpu.psw() & 0xc0), (0x9a, 0x00));
    assert_eq!(cpu.step(&mut bus), 1);
    assert_eq!((cpu.a(), cpu.psw() & 0x80), (0x00, 0x80));
}

#[test]
fn add_with_carry_sets_carry_and_auxiliary_carry() {
    // MOV A,#0Fh ; ADD A,#F1h ; ADDC A,#00h
    let mut bus = TestBus::new(&[(0, &[0x23, 0x0f, 0x03, 0xf1, 0x13, 0x00])]);
    let mut cpu = Mcs48Cpu::new(64);
    run(&mut cpu, &mut bus, 2);
    assert_eq!((cpu.a(), cpu.psw() & 0xc0), (0x00, 0xc0));
    cpu.step(&mut bus);
    assert_eq!((cpu.a(), cpu.psw() & 0xc0), (0x01, 0x00));
}

#[test]
fn register_banks_and_indirect_addressing_use_data_ram() {
    // MOV R0,#20h ; SEL RB1 ; MOV R0,#30h ; MOV @R0,#55h ; SEL RB0 ; MOV A,R0 ; XCH A,@R0
    let code = [0xb8, 0x20, 0xd5, 0xb8, 0x30, 0xb0, 0x55, 0xc5, 0xf8, 0x20];
    let mut bus = TestBus::new(&[(0, &code)]);
    let mut cpu = Mcs48Cpu::new(64);
    run(&mut cpu, &mut bus, 7);
    assert_eq!(cpu.ram()[0], 0x20);
    assert_eq!(cpu.ram()[24], 0x30);
    assert_eq!(cpu.ram()[0x30], 0x55);
    assert_eq!(cpu.a(), 0x00);
    assert_eq!(cpu.ram()[0x20], 0x20);
    assert_eq!(cpu.psw() & 0x10, 0);
}

#[test]
fn call_pushes_pc_and_psw_and_ret_keeps_psw() {
    // 000: CLR C ; CPL C ; CALL 123h ; NOP     123: CLR C ; RET
    let mut bus = TestBus::new(&[(0, &[0x97, 0xa7, 0x34, 0x23, 0x00]), (0x123, &[0x97, 0x83])]);
    let mut cpu = Mcs48Cpu::new(64);
    run(&mut cpu, &mut bus, 3);
    assert_eq!(cpu.pc(), 0x123);
    assert_eq!(cpu.psw() & 0x07, 1);
    assert_eq!(&cpu.ram()[8..10], &[0x04, 0x80]);
    assert_eq!(run(&mut cpu, &mut bus, 2), 3);
    assert_eq!((cpu.pc(), cpu.psw() & 0x87), (0x004, 0x00));
}

#[test]
fn djnz_loop_counts_two_cycles_per_iteration() {
    // MOV R2,#3 ; loop: DJNZ R2,loop
    let mut bus = TestBus::new(&[(0, &[0xba, 0x03, 0xea, 0x02, 0x00])]);
    let mut cpu = Mcs48Cpu::new(64);
    assert_eq!(run(&mut cpu, &mut bus, 4), 8);
    assert_eq!(cpu.pc(), 0x004);
}

#[test]
fn conditional_jump_stays_in_the_operand_page_and_pc_wraps_in_bank() {
    // 1FEh: JZ 10h (operand at 1FFh, taken with A = 0)
    let mut bus = TestBus::new(&[
        (0, &[0x04, 0xfe]),
        (0x0fe, &[0x24, 0xfe]),
        (0x1fe, &[0xc6, 0x10]),
    ]);
    let mut cpu = Mcs48Cpu::new(64);
    run(&mut cpu, &mut bus, 3);
    assert_eq!(cpu.pc(), 0x110);

    // SEL MB1 ; JMP 7FFh -> 0xFFF ; NOP at 0xFFF wraps to 0x800.
    let mut bus = TestBus::new(&[(0, &[0xf5, 0xe4, 0xff])]);
    let mut cpu = Mcs48Cpu::new(64);
    run(&mut cpu, &mut bus, 3);
    assert_eq!(cpu.pc(), 0x800);
}

#[test]
fn movp_movp3_and_jmpp_read_program_tables() {
    // 000: MOV A,#10h ; MOVP A,@A ; MOVP3 A,@A ; JMPP @A
    let mut bus = TestBus::new(&[
        (0, &[0x23, 0x10, 0xa3, 0xe3, 0xb3]),
        (0x010, &[0x22]),
        (0x322, &[0x40]),
        (0x040, &[0x77]),
    ]);
    let mut cpu = Mcs48Cpu::new(64);
    run(&mut cpu, &mut bus, 2);
    assert_eq!(cpu.a(), 0x22);
    cpu.step(&mut bus);
    assert_eq!(cpu.a(), 0x40);
    assert_eq!(cpu.step(&mut bus), 2);
    assert_eq!(cpu.pc(), 0x077);
}

#[test]
fn ports_read_pins_through_the_latch_and_write_on_change() {
    // ANL P1,#0Fh ; IN A,P1 ; ORL P2,#01h ; OUTL P1,A ; INS A,BUS
    let mut bus = TestBus::new(&[(0, &[0x99, 0x0f, 0x09, 0x8a, 0x01, 0x39, 0x08])]);
    bus.p1_pins = 0x5a;
    bus.bus = 0x3c;
    let mut cpu = Mcs48Cpu::new(64);
    run(&mut cpu, &mut bus, 5);
    assert_eq!(cpu.port_latch(Mcs48Port::P1), 0x0a);
    assert_eq!(cpu.a(), 0x3c);
    assert_eq!(
        bus.port_writes,
        vec![
            (Mcs48Port::P1, 0x0f),
            (Mcs48Port::P2, 0xff),
            (Mcs48Port::P1, 0x0a)
        ]
    );
}

#[test]
fn expander_instructions_drive_p2_and_prog_for_the_8243() {
    // MOV A,#0Bh ; MOVD P5,A ; MOV A,#03h ; ANLD P5,A ; CLR A ; MOVD A,P5
    let code = [0x23, 0x0b, 0x3d, 0x23, 0x03, 0x9d, 0x27, 0x0d];
    let mut bus = TestBus::new(&[(0, &code)]);
    let mut cpu = Mcs48Cpu::new(64);
    run(&mut cpu, &mut bus, 2);
    assert_eq!(bus.expander.port(1), 0x0b);
    assert_eq!(
        &bus.port_writes[..2],
        &[(Mcs48Port::P2, 0xf5), (Mcs48Port::P2, 0xfb)]
    );
    assert_eq!(bus.prog_levels, vec![false, true]);
    run(&mut cpu, &mut bus, 2);
    assert_eq!(bus.expander.port(1), 0x03);
    run(&mut cpu, &mut bus, 2);
    assert_eq!(cpu.a(), 0x03);
    assert_eq!(bus.expander.p2_r(), 0x0f);
}

#[test]
fn external_interrupt_vectors_to_3_forces_a11_low_and_retr_restores() {
    // 000: EN I ; SEL MB1 ; CPL C ; NOP...   003: JMP 050h
    // 050: CLR C ; RETR
    let mut bus = TestBus::new(&[
        (0, &[0x05, 0x04, 0x10]),
        (0x003, &[0x04, 0x50]),
        (0x010, &[0xf5, 0xa7, 0x00, 0x00]),
        (0x050, &[0x97, 0x93]),
    ]);
    let mut cpu = Mcs48Cpu::new(64);
    run(&mut cpu, &mut bus, 4);
    assert_eq!(cpu.pc(), 0x012);
    cpu.set_irq_line(true);
    // Interrupt entry (2) + JMP (2); A11 is not applied inside the routine.
    assert_eq!(cpu.step(&mut bus), 4);
    assert_eq!(cpu.pc(), 0x050);
    cpu.step(&mut bus);
    assert_eq!(cpu.psw() & 0x80, 0);
    // The line is still asserted, but no nested interrupt is taken.
    cpu.step(&mut bus);
    assert_eq!(cpu.pc(), 0x012);
    assert_eq!(cpu.psw() & 0x80, 0x80);
    cpu.set_irq_line(false);
    cpu.step(&mut bus);
    assert_eq!(cpu.pc(), 0x013);
}

#[test]
fn jni_polls_the_active_low_interrupt_line() {
    // DIS I ; JNI 10h ; JNI 10h
    let mut bus = TestBus::new(&[(0, &[0x15, 0x86, 0x10, 0x86, 0x10])]);
    let mut cpu = Mcs48Cpu::new(64);
    run(&mut cpu, &mut bus, 2);
    assert_eq!(cpu.pc(), 0x003);
    cpu.set_irq_line(true);
    cpu.step(&mut bus);
    assert_eq!(cpu.pc(), 0x010);
}

#[test]
fn timer_overflows_every_8192_cycles_and_interrupts_at_7() {
    // 000: MOV A,#FFh ; MOV T,A ; STRT T ; EN TCNTI ; loop: JMP loop   007: JTF 20h
    let mut bus = TestBus::new(&[
        (0, &[0x23, 0xff, 0x62, 0x55, 0x25, 0x04, 0x05]),
        (0x007, &[0x16, 0x20]),
    ]);
    let mut cpu = Mcs48Cpu::new(64);
    run(&mut cpu, &mut bus, 5);
    assert_eq!(cpu.timer(), 0xff);
    let mut cycles = 0;
    while cpu.pc() == 0x005 {
        cycles += cpu.step(&mut bus);
        assert!(cycles < 100, "timer interrupt not taken");
    }
    // EN TCNTI and the first JMP counted 3 prescaler cycles; 15 more JMPs
    // (30) pass 32 and take the timer from FFh to 00h. The next step runs the
    // interrupt call (2) and the vector's JTF (2), which sees the flag.
    assert_eq!(cpu.timer(), 0x00);
    assert_eq!(cpu.pc(), 0x020);
    assert_eq!(cpu.psw() & 0x07, 1);
    assert_eq!(cycles, 34);
}

#[test]
fn event_counter_counts_t1_falling_edges() {
    // STRT CNT ; NOP ...
    let mut bus = TestBus::new(&[(0, &[0x45])]);
    bus.t1 = true;
    let mut cpu = Mcs48Cpu::new(64);
    cpu.step(&mut bus);
    for _ in 0..3 {
        bus.t1 = false;
        cpu.step(&mut bus);
        bus.t1 = true;
        cpu.step(&mut bus);
    }
    assert_eq!(cpu.timer(), 3);
}

#[test]
fn reset_restores_ports_and_program_counter() {
    // OUTL P1,A (A = 0) ; SEL RB1
    let mut bus = TestBus::new(&[(0, &[0x39, 0xd5])]);
    let mut cpu = Mcs48Cpu::new(64);
    run(&mut cpu, &mut bus, 2);
    cpu.reset(&mut bus);
    assert_eq!(cpu.pc(), 0);
    assert_eq!(cpu.psw(), 0x08);
    assert_eq!(cpu.port_latch(Mcs48Port::P1), 0xff);
    assert_eq!(bus.port_writes.last(), Some(&(Mcs48Port::P2, 0xff)));
}

#[test]
fn serialized_cpu_and_expander_continue_timer_ram_and_port_execution() {
    // Start timer, increment R0, publish a nibble through the 8243, loop.
    let mut bus = TestBus::new(&[(0, &[0x55, 0xb8, 0x03, 0x18, 0xf8, 0x3c, 0x04, 0x03])]);
    let mut original = Mcs48Cpu::new(64);
    run(&mut original, &mut bus, 93);
    let bytes = serde_json::to_vec(&original).unwrap();
    let mut restored: Mcs48Cpu = serde_json::from_slice(&bytes).unwrap();
    Mcs48Cpu::new(64).validate_state(&restored).unwrap();
    let mut other_bus = bus.clone();
    other_bus.expander =
        serde_json::from_slice(&serde_json::to_vec(&bus.expander).unwrap()).unwrap();
    other_bus.expander.validate_state().unwrap();
    for _ in 0..256 {
        assert_eq!(original.step(&mut bus), restored.step(&mut other_bus));
    }
    assert_eq!(
        serde_json::to_vec(&original).unwrap(),
        serde_json::to_vec(&restored).unwrap()
    );
    assert_eq!(bus.port_writes, other_bus.port_writes);
    assert_eq!(bus.prog_levels, other_bus.prog_levels);
    assert_eq!(
        serde_json::to_vec(&bus.expander).unwrap(),
        serde_json::to_vec(&other_bus.expander).unwrap()
    );
}

#[test]
fn decoded_mcu_rejects_invalid_ram_banks_and_timer_without_restricting_t1_history() {
    let runtime = Mcs48Cpu::new(64);
    for (name, invalid) in [
        ("pc", serde_json::json!(0x1000)),
        ("prev_pc", serde_json::json!(0x1000)),
        ("a11", serde_json::json!(0x400)),
        ("psw", serde_json::json!(8)),
        ("prescaler", serde_json::json!(32)),
        ("ram", serde_json::json!(vec![0; 32])),
    ] {
        let mut value = serde_json::to_value(&runtime).unwrap();
        value[name] = invalid;
        let candidate = serde_json::from_value(value).unwrap();
        assert!(
            runtime.validate_state(&candidate).is_err(),
            "accepted {name}"
        );
    }
    let mut value = serde_json::to_value(&runtime).unwrap();
    value["t1_history"] = serde_json::json!(255);
    runtime
        .validate_state(&serde_json::from_value(value).unwrap())
        .unwrap();
}

#[test]
fn expander_serialization_preserves_an_in_flight_strobe() {
    let mut original = I8243::default();
    original.p2_w(0x06); // Write P6, falling edge latches instruction.
    original.prog_w(false);
    let mut restored: I8243 =
        serde_json::from_slice(&serde_json::to_vec(&original).unwrap()).unwrap();
    restored.validate_state().unwrap();
    for chip in [&mut original, &mut restored] {
        chip.p2_w(0xb);
    }
    assert_eq!(original.prog_w(true), restored.prog_w(true));
    assert_eq!(restored.port(2), 0xb);
    let mut invalid = serde_json::to_value(&restored).unwrap();
    invalid["instruction"] = serde_json::json!(0x10);
    assert!(
        serde_json::from_value::<I8243>(invalid)
            .unwrap()
            .validate_state()
            .is_err()
    );
}
