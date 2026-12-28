use std::fmt;

use crate::{
    Sh2Bus, Sh2Cpu, Sh2DataAlignmentPolicy, Sh2Endianness, Sh2Error, Sh2InterruptRequestError,
    Sh2MaskableInterrupt, Sh2ProgramCounterError,
};

mod block_cache;
mod state;

const RAM_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TestBusError {
    address: u32,
}

impl fmt::Display for TestBusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "test RAM address {:#010x} is outside the fixture",
            self.address
        )
    }
}

impl std::error::Error for TestBusError {}

#[derive(Debug, Clone)]
struct TestBus {
    bytes: [u8; RAM_BYTES],
}

impl TestBus {
    fn with_big_endian_program(words: &[u16]) -> Self {
        let mut bus = Self {
            bytes: [0; RAM_BYTES],
        };
        for (index, word) in words.iter().copied().enumerate() {
            let offset = index * 2;
            let bytes = word.to_be_bytes();
            bus.bytes[offset] = bytes[0];
            bus.bytes[offset + 1] = bytes[1];
        }
        bus
    }

    fn put_be_u16(&mut self, address: usize, value: u16) {
        self.bytes[address..address + 2].copy_from_slice(&value.to_be_bytes());
    }

    fn put_be_u32(&mut self, address: usize, value: u32) {
        self.bytes[address..address + 4].copy_from_slice(&value.to_be_bytes());
    }
}

impl Sh2Bus for TestBus {
    type Error = TestBusError;

    fn read_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        self.bytes
            .get(address as usize)
            .copied()
            .ok_or(TestBusError { address })
    }

    fn locked_test_and_set_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        let target = self
            .bytes
            .get_mut(address as usize)
            .ok_or(TestBusError { address })?;
        let previous = *target;
        *target |= 0x80;
        Ok(previous)
    }

    fn write_u8(&mut self, address: u32, value: u8) -> Result<(), Self::Error> {
        let target = self
            .bytes
            .get_mut(address as usize)
            .ok_or(TestBusError { address })?;
        *target = value;
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct SplitViewBus {
    data: [u8; RAM_BYTES],
    instructions: [u8; RAM_BYTES],
    fetch_addresses: Vec<u32>,
    data_read_addresses: Vec<u32>,
}

impl SplitViewBus {
    fn with_big_endian_instruction_words(words: &[u16]) -> Self {
        let mut bus = Self {
            data: [0x09; RAM_BYTES],
            instructions: [0; RAM_BYTES],
            fetch_addresses: Vec::new(),
            data_read_addresses: Vec::new(),
        };
        for (index, word) in words.iter().copied().enumerate() {
            let offset = index * 2;
            let bytes = word.to_be_bytes();
            bus.instructions[offset] = bytes[0];
            bus.instructions[offset + 1] = bytes[1];
        }
        bus
    }
}

impl Sh2Bus for SplitViewBus {
    type Error = TestBusError;

    fn fetch_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        self.fetch_addresses.push(address);
        self.instructions
            .get(address as usize)
            .copied()
            .ok_or(TestBusError { address })
    }

    fn read_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        self.data_read_addresses.push(address);
        self.data
            .get(address as usize)
            .copied()
            .ok_or(TestBusError { address })
    }

    fn locked_test_and_set_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        let target = self
            .data
            .get_mut(address as usize)
            .ok_or(TestBusError { address })?;
        let previous = *target;
        *target |= 0x80;
        Ok(previous)
    }

    fn write_u8(&mut self, address: u32, value: u8) -> Result<(), Self::Error> {
        let target = self
            .data
            .get_mut(address as usize)
            .ok_or(TestBusError { address })?;
        *target = value;
        Ok(())
    }
}

/// Fixture that rejects ordinary data byte accesses so a TAS test can prove it used the required
/// one-shot locked transaction instead.
#[derive(Debug, Clone)]
struct LockedTasBus {
    instruction: [u8; 2],
    locked_value: u8,
    reject_locked_transaction: bool,
    locked_addresses: Vec<u32>,
}

impl LockedTasBus {
    fn with_instruction(opcode: u16, locked_value: u8) -> Self {
        Self {
            instruction: opcode.to_be_bytes(),
            locked_value,
            reject_locked_transaction: false,
            locked_addresses: Vec::new(),
        }
    }

    fn rejecting_instruction(opcode: u16, locked_value: u8) -> Self {
        Self {
            reject_locked_transaction: true,
            ..Self::with_instruction(opcode, locked_value)
        }
    }
}

impl Sh2Bus for LockedTasBus {
    type Error = TestBusError;

    fn fetch_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        self.instruction
            .get(address as usize)
            .copied()
            .ok_or(TestBusError { address })
    }

    fn read_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        Err(TestBusError { address })
    }

    fn locked_test_and_set_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        self.locked_addresses.push(address);
        if self.reject_locked_transaction {
            return Err(TestBusError { address });
        }

        let previous = self.locked_value;
        self.locked_value |= 0x80;
        Ok(previous)
    }

    fn write_u8(&mut self, address: u32, _value: u8) -> Result<(), Self::Error> {
        Err(TestBusError { address })
    }
}

fn big_endian_cpu() -> Sh2Cpu {
    Sh2Cpu::new(Sh2Endianness::Big)
}

fn step(cpu: &mut Sh2Cpu, bus: &mut TestBus) {
    cpu.step(bus).expect("test instruction should retire");
}

#[test]
fn maskable_interrupt_requests_require_a_real_priority_and_distinguish_autovectors() {
    assert_eq!(
        Sh2MaskableInterrupt::new(0, 0x44),
        Err(Sh2InterruptRequestError::InvalidPriority { priority: 0 })
    );
    assert_eq!(
        Sh2MaskableInterrupt::new(16, 0x44),
        Err(Sh2InterruptRequestError::InvalidPriority { priority: 16 })
    );

    let request = Sh2MaskableInterrupt::new(12, 0xa5).expect("priority 12 is maskable");
    assert_eq!(request.priority(), 12);
    assert_eq!(request.vector(), 0xa5);

    let autovector = Sh2MaskableInterrupt::autovector(12).expect("priority 12 autovectors");
    assert_eq!(autovector.priority(), 12);
    assert_eq!(autovector.vector(), 0x46);
}

#[test]
fn maskable_interrupt_entry_uses_data_vector_stack_order_and_priority_mask() {
    let mut bus = TestBus::with_big_endian_program(&[0x0009; 64]);
    bus.put_be_u32(8, 0x40);
    let mut cpu = big_endian_cpu();
    cpu.set_pc(0x10).unwrap();
    cpu.set_vbr(0);
    cpu.set_register(15, 0xc0).unwrap();
    cpu.set_status_register(1);

    let request = Sh2MaskableInterrupt::new(12, 2).unwrap();
    let delivery = cpu
        .service_maskable_interrupt(&mut bus, request)
        .expect("vector and stack are mapped")
        .expect("unmasked request enters the exception handler");

    assert_eq!(delivery.priority(), 12);
    assert_eq!(delivery.vector(), 2);
    assert_eq!(delivery.return_pc(), 0x10);
    assert_eq!(delivery.handler_pc(), 0x40);
    assert_eq!(delivery.stack_pointer_before(), 0xc0);
    assert_eq!(delivery.stack_pointer_after(), 0xb8);
    assert_eq!(delivery.saved_status_register(), 1);
    assert_eq!(delivery.minimum_core_cycles(), 8);
    assert_eq!(cpu.pc(), 0x40);
    assert_eq!(cpu.register(15), Ok(0xb8));
    assert_eq!(cpu.status_register(), 0xc1);
    assert_eq!(cpu.interrupt_mask_level(), 12);
    assert_eq!(cpu.core_cycles_elapsed(), 8);
    assert_eq!(&bus.bytes[0xb8..0xbc], &0x10_u32.to_be_bytes());
    assert_eq!(&bus.bytes[0xbc..0xc0], &1_u32.to_be_bytes());

    let handler_step = cpu.step(&mut bus).expect("handler instruction retires");
    assert_eq!(handler_step.core_cycles, 1);
    assert_eq!(cpu.core_cycles_elapsed(), 9);
}

#[test]
fn maskable_interrupt_waits_for_a_lower_mask_and_for_a_branch_delay_slot() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xa0_02, // BRA -> 0x08
        0x00_09, // delay slot
        0x00_09, // skipped
        0x00_09, // skipped
        0x00_09, // branch target
    ]);
    bus.put_be_u32(8, 8);
    let mut cpu = big_endian_cpu();
    cpu.set_vbr(0);
    cpu.set_register(15, 0xc0).unwrap();
    let request = Sh2MaskableInterrupt::new(12, 2).unwrap();

    cpu.set_status_register(0xc0);
    assert!(!cpu.can_accept_maskable_interrupt(request.priority()));
    assert!(
        cpu.service_maskable_interrupt(&mut bus, request)
            .expect("masked delivery has no bus access")
            .is_none(),
        "priority 12 remains masked by SR.IMASK 12"
    );
    assert_eq!(cpu.pc(), 0);
    assert_eq!(cpu.register(15), Ok(0xc0));

    cpu.set_status_register(0);
    let branch = cpu.step(&mut bus).unwrap();
    assert_eq!(branch.core_cycles, 2);
    assert!(cpu.is_in_delay_slot());
    assert!(!cpu.can_accept_maskable_interrupt(request.priority()));
    assert!(cpu
        .service_maskable_interrupt(&mut bus, request)
        .expect("a delay-slot boundary has no bus access")
        .is_none());

    let delay_slot = cpu.step(&mut bus).unwrap();
    assert!(delay_slot.was_delay_slot);
    assert_eq!(cpu.pc(), 8);
    assert!(cpu.can_accept_maskable_interrupt(request.priority()));
    assert!(
        cpu.service_maskable_interrupt(&mut bus, request)
            .unwrap()
            .is_some(),
        "the request is eligible immediately after the delay slot retires"
    );
}

#[test]
fn sr_control_instructions_hold_maskable_interrupt_delivery_for_one_following_instruction() {
    for control_opcode in [0x410e, 0x0102] {
        let mut bus = TestBus::with_big_endian_program(&[
            control_opcode, // LDC R1,SR or STC SR,R1
            0x0009,         // protected following instruction
            0x0009,
        ]);
        bus.put_be_u32(8, 4);
        let mut cpu = big_endian_cpu();
        cpu.set_vbr(0);
        cpu.set_status_register(0);
        cpu.set_register(1, 0).unwrap();
        cpu.set_register(15, 0xc0).unwrap();
        let request = Sh2MaskableInterrupt::new(1, 2).unwrap();

        step(&mut cpu, &mut bus);
        assert!(cpu.maskable_interrupts_inhibited());
        assert!(cpu
            .service_maskable_interrupt(&mut bus, request)
            .expect("an interlocked boundary has no bus access")
            .is_none());

        step(&mut cpu, &mut bus);
        assert!(!cpu.maskable_interrupts_inhibited());
        assert!(cpu
            .service_maskable_interrupt(&mut bus, request)
            .unwrap()
            .is_some());
    }
}

#[test]
fn rte_restores_pc_and_sr_before_its_delay_slot() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x002b, // RTE
        0xe105, // MOV #5,R1 (delay slot)
        0x0009, 0x0009, 0x0009, 0x0009, 0x0009, 0x0009, 0x0009, // return target at 0x10
    ]);
    bus.put_be_u32(0x80, 0x10);
    bus.put_be_u32(0x84, 0x0231);
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(0xf0);
    cpu.set_register(15, 0x80).unwrap();

    let rte = cpu.step(&mut bus).expect("RTE decodes");
    assert_eq!(rte.core_cycles, 4);
    assert_eq!(rte.branch_target, Some(0x10));
    assert_eq!(cpu.pc(), 2);
    assert_eq!(cpu.register(15), Ok(0x88));
    assert_eq!(cpu.status_register(), 0x0231);

    let delay_slot = cpu.step(&mut bus).expect("RTE delay slot retires");
    assert!(delay_slot.was_delay_slot);
    assert_eq!(cpu.register(1), Ok(5));
    assert_eq!(cpu.pc(), 0x10);
    assert_eq!(cpu.core_cycles_elapsed(), 5);
}

#[test]
fn trapa_saves_next_pc_and_sr_then_rte_resumes_the_following_instruction() {
    let mut program = [0x0009; 34];
    program[0] = 0xc302; // TRAPA #0x02
    program[1] = 0xe105; // MOV #5,R1 (TRAPA continuation)
    program[32] = 0x002b; // handler: RTE
    program[33] = 0x0009; // RTE delay slot
    let mut bus = TestBus::with_big_endian_program(&program);
    bus.put_be_u32(0x88, 0x40);
    let mut cpu = big_endian_cpu();
    cpu.set_vbr(0x80);
    cpu.set_status_register(0x0231);
    cpu.set_register(15, 0xe0).unwrap();

    let trap = cpu
        .step(&mut bus)
        .expect("TRAPA vector and frame are mapped");
    assert_eq!(trap.pc, 0);
    assert_eq!(trap.opcode, 0xc302);
    assert!(!trap.was_delay_slot);
    assert_eq!(trap.next_pc, 0x40);
    assert_eq!(trap.branch_target, Some(0x40));
    assert_eq!(trap.core_cycles, 8);
    assert_eq!(cpu.pc(), 0x40);
    assert_eq!(cpu.register(15), Ok(0xd8));
    assert_eq!(cpu.status_register(), 0x0231);
    assert_eq!(cpu.instructions_retired(), 1);
    assert_eq!(cpu.core_cycles_elapsed(), 8);
    assert_eq!(&bus.bytes[0xd8..0xdc], &2_u32.to_be_bytes());
    assert_eq!(&bus.bytes[0xdc..0xe0], &0x0231_u32.to_be_bytes());

    let rte = cpu.step(&mut bus).expect("handler RTE retires");
    assert_eq!(rte.next_pc, 0x42);
    assert_eq!(rte.branch_target, Some(2));
    assert_eq!(cpu.register(15), Ok(0xe0));
    assert_eq!(cpu.status_register(), 0x0231);
    let delay_slot = cpu.step(&mut bus).expect("RTE delay slot retires");
    assert!(delay_slot.was_delay_slot);
    assert_eq!(cpu.pc(), 2);

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(1), Ok(5));
    assert_eq!(cpu.pc(), 4);
}

#[test]
fn trapa_in_a_branch_delay_slot_is_rejected_before_stack_or_vector_access() {
    let mut bus = SplitViewBus::with_big_endian_instruction_words(&[
        0xa002, // BRA -> 0x08
        0xc302, // TRAPA #0x02 (delay slot)
        0x0009, 0x0009, 0x0009,
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_register(15, 0xc0).unwrap();

    cpu.step(&mut bus).expect("BRA retires");
    let data_accesses_before_trap = bus.data_read_addresses.len();
    assert!(matches!(
        cpu.step(&mut bus),
        Err(Sh2Error::IllegalDelaySlotInstruction {
            pc: 2,
            opcode: 0xc302,
        })
    ));
    assert_eq!(bus.data_read_addresses.len(), data_accesses_before_trap);
    assert_eq!(cpu.pc(), 2);
    assert_eq!(cpu.register(15), Ok(0xc0));
    assert_eq!(cpu.pending_branch_target(), Some(8));
    assert_eq!(cpu.instructions_retired(), 1);
}

#[test]
fn trapa_vector_read_failure_leaves_cpu_state_and_exception_frame_unchanged() {
    let mut bus = TestBus::with_big_endian_program(&[0xc302]);
    let mut cpu = big_endian_cpu();
    cpu.set_vbr(0x100);
    cpu.set_status_register(0x0231);
    cpu.set_register(15, 0xc0).unwrap();

    assert!(matches!(
        cpu.step(&mut bus),
        Err(Sh2Error::Bus(TestBusError { address: 0x108 }))
    ));
    assert!(!cpu.exception_entry_faulted());
    assert_eq!(cpu.pc(), 0);
    assert_eq!(cpu.register(15), Ok(0xc0));
    assert_eq!(cpu.status_register(), 0x0231);
    assert_eq!(cpu.instructions_retired(), 0);
    assert_eq!(cpu.core_cycles_elapsed(), 0);
}

#[test]
fn failed_trapa_stack_write_requires_reset_before_execution_can_continue() {
    let mut bus = TestBus::with_big_endian_program(&[0xc302; 32]);
    bus.put_be_u32(8, 0x10);
    let mut cpu = big_endian_cpu();
    cpu.set_vbr(0);
    cpu.set_status_register(0x0231);
    cpu.set_register(15, 4).unwrap();

    assert!(matches!(
        cpu.step(&mut bus),
        Err(Sh2Error::Bus(TestBusError {
            address: 0xffff_fffc
        }))
    ));
    assert!(cpu.exception_entry_faulted());
    assert_eq!(cpu.pc(), 0);
    assert_eq!(cpu.register(15), Ok(4));
    assert_eq!(cpu.status_register(), 0x0231);
    assert_eq!(cpu.instructions_retired(), 0);
    assert_eq!(cpu.core_cycles_elapsed(), 0);
    assert_eq!(
        &bus.bytes[0..4],
        &0x0231_u32.to_be_bytes(),
        "the first frame write may already be visible, so the CPU must not continue"
    );
    assert!(matches!(
        cpu.step(&mut bus),
        Err(Sh2Error::ExceptionEntryFaulted)
    ));

    cpu.reset(0).unwrap();
    assert!(!cpu.exception_entry_faulted());
}

#[test]
fn sleep_waits_for_an_eligible_interrupt_and_replays_once_after_rte() {
    let mut program = [0x0009; 34];
    program[0] = 0x001b; // SLEEP
    program[1] = 0x0009; // continuation after the resumed SLEEP
    program[32] = 0x002b; // IRQ handler: RTE
    program[33] = 0x0009; // RTE delay slot
    let mut bus = SplitViewBus::with_big_endian_instruction_words(&program);
    bus.data[8..12].copy_from_slice(&0x40_u32.to_be_bytes());
    let mut cpu = big_endian_cpu();
    cpu.set_vbr(0);
    cpu.set_register(15, 0xc0).unwrap();
    cpu.set_status_register(0);
    let request = Sh2MaskableInterrupt::new(12, 2).unwrap();

    let sleep = cpu.step(&mut bus).expect("SLEEP itself retires once");
    assert_eq!(sleep.pc, 0);
    assert_eq!(sleep.next_pc, 0);
    assert_eq!(sleep.core_cycles, 3);
    assert!(cpu.is_sleeping());
    assert_eq!(cpu.pc(), 0);
    assert_eq!(cpu.instructions_retired(), 1);
    let fetches_after_sleep = bus.fetch_addresses.len();

    assert!(matches!(cpu.step(&mut bus), Err(Sh2Error::Sleeping)));
    assert_eq!(
        bus.fetch_addresses.len(),
        fetches_after_sleep,
        "a sleeping CPU does not fetch or re-retire SLEEP"
    );

    cpu.set_status_register(12 << 4);
    let reads_before_masked_request = bus.data_read_addresses.len();
    assert!(cpu
        .service_maskable_interrupt(&mut bus, request)
        .expect("a masked request has no bus access")
        .is_none());
    assert!(cpu.is_sleeping());
    assert_eq!(cpu.pc(), 0);
    assert_eq!(cpu.register(15), Ok(0xc0));
    assert_eq!(bus.data_read_addresses.len(), reads_before_masked_request);

    cpu.set_status_register(0);
    let delivery = cpu
        .service_maskable_interrupt(&mut bus, request)
        .expect("the vector and stack are mapped")
        .expect("an eligible IRQ exits SLEEP through exception entry");
    assert_eq!(delivery.return_pc(), 0);
    assert_eq!(delivery.handler_pc(), 0x40);
    assert!(!cpu.is_sleeping());
    assert_eq!(cpu.pc(), 0x40);
    assert_eq!(&bus.data[0xb8..0xbc], &0_u32.to_be_bytes());

    let rte = cpu.step(&mut bus).expect("handler RTE retires");
    assert_eq!(rte.next_pc, 0x42);
    let delay_slot = cpu.step(&mut bus).expect("RTE delay slot retires");
    assert!(delay_slot.was_delay_slot);
    assert_eq!(cpu.pc(), 0);

    let resume = cpu
        .step(&mut bus)
        .expect("the resumed SLEEP advances exactly once");
    assert_eq!(resume.pc, 0);
    assert_eq!(resume.next_pc, 2);
    assert_eq!(resume.core_cycles, 3);
    assert!(!cpu.is_sleeping());
    let continuation = cpu
        .step(&mut bus)
        .expect("ordinary execution resumes after the one-time SLEEP replay");
    assert_eq!(continuation.pc, 2);
    assert_eq!(cpu.pc(), 4);
}

#[test]
fn sleep_in_a_branch_delay_slot_is_an_explicit_bounded_core_boundary() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xa002, // BRA -> 0x08
        0x001b, // SLEEP (delay slot)
        0x0009, 0x0009, 0x0009,
    ]);
    let mut cpu = big_endian_cpu();

    step(&mut cpu, &mut bus);
    assert!(matches!(
        cpu.step(&mut bus),
        Err(Sh2Error::UnsupportedSleepDelaySlot { pc: 2 })
    ));
    assert!(!cpu.is_sleeping());
    assert_eq!(cpu.pc(), 2);
    assert_eq!(cpu.pending_branch_target(), Some(8));
    assert_eq!(cpu.instructions_retired(), 1);
}

#[test]
fn reset_and_explicit_pc_assignment_clear_sleep_state() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x001b, // SLEEP
        0x0009, // NOP
    ]);
    let mut cpu = big_endian_cpu();

    step(&mut cpu, &mut bus);
    assert!(cpu.is_sleeping());
    cpu.set_pc(2).unwrap();
    assert!(!cpu.is_sleeping());
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.pc(), 4);

    cpu.reset(0).unwrap();
    step(&mut cpu, &mut bus);
    assert!(cpu.is_sleeping());
    cpu.reset(2).unwrap();
    assert!(!cpu.is_sleeping());
}

#[test]
fn dt_decrements_then_sets_t_only_when_the_result_is_zero() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x4110, // DT R1
        0x4110, // DT R1
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_register(1, 2).unwrap();

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(1), Ok(1));
    assert!(!cpu.t());

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(1), Ok(0));
    assert!(cpu.t());
}

#[test]
fn cmp_str_and_xtrct_cover_per_byte_matching_and_register_aliases() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x212c, // CMP/STR R2,R1
        0x212c, // CMP/STR R2,R1
        0x212d, // XTRCT R2,R1
        0x211d, // XTRCT R1,R1
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(0x0300);
    cpu.set_register(1, 0x1211_2233).unwrap();
    cpu.set_register(2, 0x9911_aabb).unwrap();

    let matching_bytes = cpu.step(&mut bus).expect("CMP/STR retires");
    assert_eq!(matching_bytes.core_cycles, 1);
    assert!(cpu.t(), "one aligned byte pair matches");
    assert_eq!(cpu.status_register(), 0x0301);
    assert_eq!(cpu.register(1), Ok(0x1211_2233));
    assert_eq!(cpu.register(2), Ok(0x9911_aabb));

    cpu.set_register(1, 0x1122_3344).unwrap();
    cpu.set_register(2, 0x5566_7788).unwrap();
    step(&mut cpu, &mut bus);
    assert!(!cpu.t(), "no aligned byte pair matches");
    assert_eq!(cpu.status_register(), 0x0300);

    cpu.set_register(1, 0x89ab_cdef).unwrap();
    cpu.set_register(2, 0x0123_4567).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(1), Ok(0x4567_89ab));
    assert!(!cpu.t(), "XTRCT leaves T unchanged");

    cpu.set_register(1, 0x0123_4567).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(
        cpu.register(1),
        Ok(0x4567_0123),
        "XTRCT with Rm == Rn snapshots the source before writing Rn"
    );
}

#[test]
fn rotates_preserve_other_status_bits_and_use_the_previous_t_as_carry() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x4104, // ROTL R1
        0x4105, // ROTR R1
        0x4124, // ROTCL R1
        0x4125, // ROTCR R1
    ]);
    let mut cpu = big_endian_cpu();

    cpu.set_status_register(0x0300);
    cpu.set_register(1, 0x8000_0001).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(1), Ok(3));
    assert_eq!(cpu.status_register(), 0x0301);

    cpu.set_status_register(0x0300);
    cpu.set_register(1, 0x8000_0001).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(1), Ok(0xc000_0000));
    assert_eq!(cpu.status_register(), 0x0301);

    cpu.set_status_register(0x0301);
    cpu.set_register(1, 0x7fff_ffff).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(1), Ok(u32::MAX));
    assert_eq!(cpu.status_register(), 0x0300);

    cpu.set_status_register(0x0301);
    cpu.set_register(1, 0).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(1), Ok(0x8000_0000));
    assert_eq!(cpu.status_register(), 0x0300);
}

#[test]
fn rotate_through_carry_is_valid_in_a_branch_delay_slot() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xa002, // BRA -> 0x08
        0x4124, // ROTCL R1 (delay slot)
        0x0009, 0x0009, 0x0009,
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(1);
    cpu.set_register(1, 0x8000_0000).unwrap();

    step(&mut cpu, &mut bus);
    let rotate = cpu.step(&mut bus).expect("delay-slot ROTCL retires");
    assert!(rotate.was_delay_slot);
    assert_eq!(rotate.core_cycles, 1);
    assert_eq!(cpu.register(1), Ok(1));
    assert!(cpu.t());
    assert_eq!(cpu.pc(), 8);
}

#[test]
fn multiply_and_clear_mac_instructions_preserve_status_and_publish_exact_halves() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x430a, // LDS R3,MACH
        0x0127, // MUL.L R2,R1
        0x212f, // MULS.W R2,R1
        0x3125, // DMULU.L R2,R1
        0x312d, // DMULS.L R2,R1
        0x0028, // CLRMAC
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(0x03f3);
    cpu.set_register(3, 0xdead_beef).unwrap();
    step(&mut cpu, &mut bus);

    cpu.set_register(1, u32::MAX).unwrap();
    cpu.set_register(2, 2).unwrap();
    let mul_long = cpu.step(&mut bus).expect("MUL.L retires");
    assert_eq!(mul_long.core_cycles, 2);
    assert_eq!(cpu.mach(), 0xdead_beef);
    assert_eq!(cpu.macl(), 0xffff_fffe);
    assert_eq!(cpu.status_register(), 0x03f3);

    cpu.set_register(1, 0xffff_8000).unwrap();
    cpu.set_register(2, 3).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.mach(), 0xdead_beef);
    assert_eq!(cpu.macl(), 0xfffe_8000);
    assert_eq!(cpu.status_register(), 0x03f3);

    cpu.set_register(1, u32::MAX).unwrap();
    cpu.set_register(2, 2).unwrap();
    let dmul_unsigned = cpu.step(&mut bus).expect("DMULU.L retires");
    assert_eq!(dmul_unsigned.core_cycles, 2);
    assert_eq!(cpu.mach(), 1);
    assert_eq!(cpu.macl(), 0xffff_fffe);
    assert_eq!(cpu.status_register(), 0x03f3);

    cpu.set_register(1, 0x8000_0000).unwrap();
    cpu.set_register(2, 2).unwrap();
    let dmul_signed = cpu.step(&mut bus).expect("DMULS.L retires");
    assert_eq!(dmul_signed.core_cycles, 2);
    assert_eq!(cpu.mach(), u32::MAX);
    assert_eq!(cpu.macl(), 0);
    assert_eq!(cpu.status_register(), 0x03f3);

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.mach(), 0);
    assert_eq!(cpu.macl(), 0);
    assert_eq!(cpu.status_register(), 0x03f3);
}

#[test]
fn div0_and_div1_update_only_q_m_t_with_the_documented_32_step_state_machine() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x0019, // DIV0U
        0x2127, // DIV0S R2,R1
        0x2127, 0x2127, 0x2127, 0x3124, // DIV1 R2,R1
        0x3124, 0x3124, 0x3124, 0x3124, 0x3124, 0x3124, 0x3124,
    ]);
    let mut cpu = big_endian_cpu();

    cpu.set_status_register(0x03f3);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.status_register(), 0x00f2);

    for (dividend, divisor, expected_qmt) in [
        (0x0000_0000, 0x0000_0000, 0x0000_0000),
        (0x0000_0000, 0x8000_0000, 0x0000_0201),
        (0x8000_0000, 0x0000_0000, 0x0000_0101),
        (0x8000_0000, 0x8000_0000, 0x0000_0300),
    ] {
        cpu.set_status_register(0x00f2);
        cpu.set_register(1, dividend).unwrap();
        cpu.set_register(2, divisor).unwrap();
        step(&mut cpu, &mut bus);
        assert_eq!(cpu.status_register(), 0x00f2 | expected_qmt);
    }

    for (old_qmt, dividend, divisor, expected_dividend, expected_qmt) in [
        (
            0x0000_0000,
            0x0000_0000,
            0x0000_0001,
            0xffff_ffff,
            0x0000_0100,
        ),
        (
            0x0000_0001,
            0x8000_0001,
            0x0000_0001,
            0x0000_0002,
            0x0000_0100,
        ),
        (
            0x0000_0201,
            0x0000_0001,
            0x0000_0001,
            0x0000_0004,
            0x0000_0301,
        ),
        (
            0x0000_0200,
            0xffff_ffff,
            0x0000_0002,
            0x0000_0000,
            0x0000_0301,
        ),
        (
            0x0000_0100,
            0x0000_0001,
            0x0000_0001,
            0x0000_0003,
            0x0000_0001,
        ),
        (
            0x0000_0101,
            0xffff_ffff,
            0x0000_0002,
            0x0000_0001,
            0x0000_0001,
        ),
        (
            0x0000_0300,
            0x0000_0000,
            0x0000_0001,
            0xffff_ffff,
            0x0000_0200,
        ),
        (
            0x0000_0301,
            0x8000_0001,
            0x0000_0001,
            0x0000_0002,
            0x0000_0200,
        ),
    ] {
        cpu.set_status_register(0x00f2 | old_qmt);
        cpu.set_register(1, dividend).unwrap();
        cpu.set_register(2, divisor).unwrap();
        let div1 = cpu.step(&mut bus).expect("DIV1 retires");
        assert_eq!(div1.core_cycles, 1);
        assert_eq!(cpu.register(1), Ok(expected_dividend));
        assert_eq!(cpu.status_register(), 0x00f2 | expected_qmt);
    }
}

#[test]
fn div1_is_valid_in_a_branch_delay_slot() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xa002, // BRA -> 0x08
        0x3124, // DIV1 R2,R1 (delay slot)
        0x0009, 0x0009, 0x0009,
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(0);
    cpu.set_register(1, 0).unwrap();
    cpu.set_register(2, 1).unwrap();

    step(&mut cpu, &mut bus);
    let div1 = cpu.step(&mut bus).expect("delay-slot DIV1 retires");
    assert!(div1.was_delay_slot);
    assert_eq!(cpu.register(1), Ok(u32::MAX));
    assert_eq!(cpu.status_register(), 0x0100);
    assert_eq!(cpu.pc(), 8);
}

#[test]
fn mac_long_preserves_status_uses_ordered_postincrements_and_saturates_to_48_bits() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x410a, // LDS R1,MACH
        0x421a, // LDS R2,MACL
        0x034f, // MAC.L @R4+,@R3+
        0x055f, // MAC.L @R5+,@R5+
    ]);
    bus.put_be_u32(0x80, 0xffff_fffe); // -2
    bus.put_be_u32(0x84, 3);
    bus.put_be_u32(0x90, 2);
    bus.put_be_u32(0x94, 3);
    bus.put_be_u32(0xa0, 1);
    bus.put_be_u32(0xa4, 1);
    bus.put_be_u32(0xa8, u32::MAX); // -1
    bus.put_be_u32(0xac, 1);
    let mut cpu = big_endian_cpu();

    cpu.set_status_register(0x0301);
    cpu.set_register(1, u32::MAX).unwrap();
    cpu.set_register(2, u32::MAX).unwrap();
    cpu.set_register(3, 0x80).unwrap();
    cpu.set_register(4, 0x84).unwrap();
    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    let mac = cpu.step(&mut bus).expect("MAC.L sources are mapped");
    assert_eq!(mac.core_cycles, 3);
    assert_eq!(cpu.mach(), u32::MAX);
    assert_eq!(cpu.macl(), 0xffff_fff9);
    assert_eq!(cpu.register(3), Ok(0x84));
    assert_eq!(cpu.register(4), Ok(0x88));
    assert_eq!(cpu.status_register(), 0x0301);

    cpu.set_pc(0).unwrap();
    cpu.set_status_register(0x0301);
    cpu.set_register(1, 0).unwrap();
    cpu.set_register(2, 0).unwrap();
    cpu.set_register(5, 0x90).unwrap();
    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    cpu.set_pc(6).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.mach(), 0);
    assert_eq!(cpu.macl(), 6);
    assert_eq!(cpu.register(5), Ok(0x98), "Rn == Rm advances twice");
    assert_eq!(cpu.status_register(), 0x0301);

    cpu.set_pc(0).unwrap();
    cpu.set_status_register(0x0303);
    cpu.set_register(1, 0x0000_7fff).unwrap();
    cpu.set_register(2, u32::MAX).unwrap();
    cpu.set_register(3, 0xa0).unwrap();
    cpu.set_register(4, 0xa4).unwrap();
    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.mach(), 0x0000_7fff);
    assert_eq!(cpu.macl(), u32::MAX);
    assert_eq!(cpu.status_register(), 0x0303);

    cpu.set_pc(0).unwrap();
    cpu.set_status_register(0x0303);
    cpu.set_register(1, 0xffff_8000).unwrap();
    cpu.set_register(2, 0).unwrap();
    cpu.set_register(3, 0xa8).unwrap();
    cpu.set_register(4, 0xac).unwrap();
    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.mach(), 0xffff_8000);
    assert_eq!(cpu.macl(), 0);
    assert_eq!(cpu.status_register(), 0x0303);
}

#[test]
fn mac_word_preserves_sh2_mach_in_saturated_mode_and_reads_aliases_in_order() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x410a, // LDS R1,MACH
        0x421a, // LDS R2,MACL
        0x434f, // MAC.W @R4+,@R3+
        0x455f, // MAC.W @R5+,@R5+
    ]);
    bus.put_be_u16(0xb0, 3);
    bus.put_be_u16(0xb2, 0xfffc); // -4
    bus.put_be_u16(0xc0, 2);
    bus.put_be_u16(0xc2, 3);
    bus.put_be_u16(0xd0, 1);
    bus.put_be_u16(0xd2, 1);
    bus.put_be_u16(0xd4, 0xffff); // -1
    bus.put_be_u16(0xd6, 1);
    let mut cpu = big_endian_cpu();

    cpu.set_status_register(0x0301);
    cpu.set_register(1, u32::MAX).unwrap();
    cpu.set_register(2, 0xffff_fffe).unwrap();
    cpu.set_register(3, 0xb0).unwrap();
    cpu.set_register(4, 0xb2).unwrap();
    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    let mac = cpu.step(&mut bus).expect("MAC.W sources are mapped");
    assert_eq!(mac.core_cycles, 3);
    assert_eq!(cpu.mach(), u32::MAX);
    assert_eq!(cpu.macl(), 0xffff_fff2);
    assert_eq!(cpu.register(3), Ok(0xb2));
    assert_eq!(cpu.register(4), Ok(0xb4));
    assert_eq!(cpu.status_register(), 0x0301);

    cpu.set_pc(0).unwrap();
    cpu.set_status_register(0x0301);
    cpu.set_register(1, 0).unwrap();
    cpu.set_register(2, 0).unwrap();
    cpu.set_register(5, 0xc0).unwrap();
    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    cpu.set_pc(6).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.mach(), 0);
    assert_eq!(cpu.macl(), 6);
    assert_eq!(cpu.register(5), Ok(0xc4), "Rn == Rm advances twice");
    assert_eq!(cpu.status_register(), 0x0301);

    cpu.set_pc(0).unwrap();
    cpu.set_status_register(0x0303);
    cpu.set_register(1, 0x2468_ace0).unwrap();
    cpu.set_register(2, 0x7fff_ffff).unwrap();
    cpu.set_register(3, 0xd0).unwrap();
    cpu.set_register(4, 0xd2).unwrap();
    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.mach(), 0x2468_ace0);
    assert_eq!(cpu.macl(), 0x7fff_ffff);
    assert_eq!(cpu.status_register(), 0x0303);

    cpu.set_pc(0).unwrap();
    cpu.set_status_register(0x0303);
    cpu.set_register(1, 0x2468_ace0).unwrap();
    cpu.set_register(2, 0x8000_0000).unwrap();
    cpu.set_register(3, 0xd4).unwrap();
    cpu.set_register(4, 0xd6).unwrap();
    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.mach(), 0x2468_ace0);
    assert_eq!(cpu.macl(), 0x8000_0000);
    assert_eq!(cpu.status_register(), 0x0303);
}

#[test]
fn mac_long_second_read_failure_does_not_commit_mac_but_keeps_the_completed_postincrement() {
    let mut bus = TestBus::with_big_endian_program(&[0x034f]); // MAC.L @R4+,@R3+
    let mut cpu = big_endian_cpu();
    cpu.set_register(3, 0xfc).unwrap();
    cpu.set_register(4, 0x100).unwrap();

    assert!(matches!(
        cpu.step(&mut bus),
        Err(Sh2Error::Bus(TestBusError { address: 0x100 }))
    ));
    assert_eq!(cpu.mach(), 0);
    assert_eq!(cpu.macl(), 0);
    assert_eq!(cpu.register(3), Ok(0x100));
    assert_eq!(cpu.register(4), Ok(0x100));
    assert_eq!(cpu.pc(), 0);
    assert_eq!(cpu.instructions_retired(), 0);
    assert_eq!(cpu.core_cycles_elapsed(), 0);
}

#[test]
fn mac_word_is_valid_in_a_branch_delay_slot() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xa002, // BRA -> 0x08
        0x434f, // MAC.W @R4+,@R3+ (delay slot)
        0x0009, 0x0009, 0x0009,
    ]);
    bus.put_be_u16(0x70, 2);
    bus.put_be_u16(0x72, 3);
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(0x0301);
    cpu.set_register(3, 0x70).unwrap();
    cpu.set_register(4, 0x72).unwrap();

    step(&mut cpu, &mut bus);
    let mac = cpu.step(&mut bus).expect("delay-slot MAC.W retires");
    assert!(mac.was_delay_slot);
    assert_eq!(mac.core_cycles, 3);
    assert_eq!(cpu.mach(), 0);
    assert_eq!(cpu.macl(), 6);
    assert_eq!(cpu.register(3), Ok(0x72));
    assert_eq!(cpu.register(4), Ok(0x74));
    assert_eq!(cpu.status_register(), 0x0301);
    assert_eq!(cpu.pc(), 8);
}

#[test]
fn gbr_byte_logic_uses_r0_as_the_address_and_preserves_t_for_read_modify_write_forms() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xccf0, // TST.B #0xf0,@(R0,GBR)
        0xcd0f, // AND.B #0x0f,@(R0,GBR)
        0xceff, // XOR.B #0xff,@(R0,GBR)
        0xcf80, // OR.B #0x80,@(R0,GBR)
    ]);
    bus.bytes[0x30] = 0x30;
    let mut cpu = big_endian_cpu();
    cpu.set_gbr(0x20);
    cpu.set_register(0, 0x10).unwrap();
    cpu.set_status_register(0x0301);

    let test = cpu.step(&mut bus).expect("TST.B source is mapped");
    assert_eq!(test.core_cycles, 3);
    assert!(!cpu.t(), "0x30 & 0xf0 is nonzero");
    assert_eq!(cpu.status_register(), 0x0300);
    assert_eq!(bus.bytes[0x30], 0x30, "TST.B does not write memory");

    let and = cpu.step(&mut bus).expect("AND.B source is mapped");
    assert_eq!(and.core_cycles, 3);
    assert_eq!(bus.bytes[0x30], 0);
    assert_eq!(cpu.status_register(), 0x0300);

    step(&mut cpu, &mut bus);
    assert_eq!(bus.bytes[0x30], u8::MAX);
    assert_eq!(cpu.status_register(), 0x0300);

    step(&mut cpu, &mut bus);
    assert_eq!(bus.bytes[0x30], u8::MAX);
    assert_eq!(cpu.status_register(), 0x0300);
}

#[test]
fn gbr_byte_logic_is_valid_in_a_branch_delay_slot() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xa002, // BRA -> 0x08
        0xccff, // TST.B #0xff,@(R0,GBR) (delay slot)
        0x0009, 0x0009, 0x0009,
    ]);
    bus.bytes[0x50] = 0;
    let mut cpu = big_endian_cpu();
    cpu.set_gbr(0x40);
    cpu.set_register(0, 0x10).unwrap();
    cpu.set_status_register(0x0300);

    step(&mut cpu, &mut bus);
    let test = cpu.step(&mut bus).expect("delay-slot TST.B retires");
    assert!(test.was_delay_slot);
    assert_eq!(test.core_cycles, 3);
    assert!(cpu.t());
    assert_eq!(cpu.status_register(), 0x0301);
    assert_eq!(cpu.pc(), 8);
}

#[test]
fn tas_byte_sets_bit_seven_and_changes_only_t() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x411b, // TAS.B @R1
        0x411b, // TAS.B @R1
        0x411b, // TAS.B @R1
    ]);
    bus.bytes[0x40] = 0;
    bus.bytes[0x41] = 0x7f;
    bus.bytes[0x42] = 0x80;
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(0x0300);
    cpu.set_register(1, 0x40).unwrap();

    let zero = cpu.step(&mut bus).expect("TAS.B source is mapped");
    assert_eq!(zero.core_cycles, 4);
    assert!(cpu.t());
    assert_eq!(cpu.status_register(), 0x0301);
    assert_eq!(bus.bytes[0x40], 0x80);
    assert_eq!(cpu.register(1), Ok(0x40));

    cpu.set_register(1, 0x41).unwrap();
    let nonzero = cpu.step(&mut bus).expect("TAS.B source is mapped");
    assert_eq!(nonzero.core_cycles, 4);
    assert!(!cpu.t());
    assert_eq!(cpu.status_register(), 0x0300);
    assert_eq!(bus.bytes[0x41], 0xff);
    assert_eq!(cpu.register(1), Ok(0x41));

    cpu.set_register(1, 0x42).unwrap();
    step(&mut cpu, &mut bus);
    assert!(!cpu.t());
    assert_eq!(cpu.status_register(), 0x0300);
    assert_eq!(bus.bytes[0x42], 0x80);
    assert_eq!(cpu.register(1), Ok(0x42));
    assert_eq!(cpu.pc(), 6);
    assert_eq!(cpu.instructions_retired(), 3);
    assert_eq!(cpu.core_cycles_elapsed(), 12);
}

#[test]
fn tas_byte_requires_one_locked_bus_transaction_and_does_not_retire_on_failure() {
    let mut bus = LockedTasBus::with_instruction(0x421b, 0); // TAS.B @R2
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(0x0300);
    cpu.set_register(2, 0x70).unwrap();

    let success = cpu
        .step(&mut bus)
        .expect("the fixture only accepts a locked TAS transaction");
    assert_eq!(success.core_cycles, 4);
    assert_eq!(bus.locked_addresses, vec![0x70]);
    assert_eq!(bus.locked_value, 0x80);
    assert!(cpu.t());
    assert_eq!(cpu.status_register(), 0x0301);
    assert_eq!(cpu.register(2), Ok(0x70));
    assert_eq!(cpu.pc(), 2);
    assert_eq!(cpu.instructions_retired(), 1);

    let mut rejecting_bus = LockedTasBus::rejecting_instruction(0x421b, 0x23);
    let mut rejecting_cpu = big_endian_cpu();
    rejecting_cpu.set_status_register(0x0301);
    rejecting_cpu.set_register(2, 0x90).unwrap();

    assert!(matches!(
        rejecting_cpu.step(&mut rejecting_bus),
        Err(Sh2Error::Bus(TestBusError { address: 0x90 }))
    ));
    assert_eq!(rejecting_bus.locked_addresses, vec![0x90]);
    assert_eq!(rejecting_bus.locked_value, 0x23);
    assert_eq!(rejecting_cpu.status_register(), 0x0301);
    assert_eq!(rejecting_cpu.register(2), Ok(0x90));
    assert_eq!(rejecting_cpu.pc(), 0);
    assert_eq!(rejecting_cpu.instructions_retired(), 0);
    assert_eq!(rejecting_cpu.core_cycles_elapsed(), 0);
}

#[test]
fn tas_byte_is_valid_in_a_branch_delay_slot() {
    let mut bus = SplitViewBus::with_big_endian_instruction_words(&[
        0xa002, // BRA -> 0x08
        0x431b, // TAS.B @R3 (delay slot)
        0x0009, 0x0009, 0x0009,
    ]);
    bus.data[0x50] = 0;
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(0x0300);
    cpu.set_register(3, 0x50).unwrap();

    cpu.step(&mut bus).expect("BRA retires");
    let tas = cpu.step(&mut bus).expect("delay-slot TAS.B retires");
    assert!(tas.was_delay_slot);
    assert_eq!(tas.core_cycles, 4);
    assert!(cpu.t());
    assert_eq!(bus.data[0x50], 0x80);
    assert_eq!(cpu.register(3), Ok(0x50));
    assert_eq!(cpu.pc(), 8);
    assert_eq!(cpu.instructions_retired(), 2);
    assert_eq!(cpu.core_cycles_elapsed(), 6);
}

#[test]
fn stc_and_ldc_long_control_forms_preserve_values_stack_order_and_sr_interlock() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x4103, // STC.L SR,@-R1
        0x4113, // STC.L GBR,@-R1
        0x4123, // STC.L VBR,@-R1
        0x4227, // LDC.L @R2+,VBR
        0x4217, // LDC.L @R2+,GBR
        0x4207, // LDC.L @R2+,SR
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(0x0131);
    cpu.set_gbr(0x1122_3344);
    cpu.set_vbr(0x5566_7788);
    cpu.set_register(1, 0xf0).unwrap();

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(1), Ok(0xec));
    assert_eq!(&bus.bytes[0xec..0xf0], &0x0131_u32.to_be_bytes());
    assert!(cpu.maskable_interrupts_inhibited());

    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(1), Ok(0xe4));
    assert_eq!(&bus.bytes[0xe8..0xec], &0x1122_3344_u32.to_be_bytes());
    assert_eq!(&bus.bytes[0xe4..0xe8], &0x5566_7788_u32.to_be_bytes());
    assert!(!cpu.maskable_interrupts_inhibited());

    cpu.set_status_register(0);
    cpu.set_gbr(0);
    cpu.set_vbr(0);
    cpu.set_register(2, 0xe4).unwrap();

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.vbr(), 0x5566_7788);
    assert_eq!(cpu.register(2), Ok(0xe8));
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.gbr(), 0x1122_3344);
    assert_eq!(cpu.register(2), Ok(0xec));
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.status_register(), 0x0131);
    assert_eq!(cpu.register(2), Ok(0xf0));
    assert!(cpu.maskable_interrupts_inhibited());
}

#[test]
fn long_control_register_transfers_leave_registers_unchanged_when_the_bus_rejects_them() {
    let mut store_bus = TestBus::with_big_endian_program(&[0x4103]); // STC.L SR,@-R1
    let mut store_cpu = big_endian_cpu();
    store_cpu.set_status_register(0x0131);
    store_cpu.set_register(1, 0).unwrap();

    assert!(matches!(
        store_cpu.step(&mut store_bus),
        Err(Sh2Error::Bus(TestBusError {
            address: 0xffff_fffc
        }))
    ));
    assert_eq!(store_cpu.register(1), Ok(0));
    assert_eq!(store_cpu.status_register(), 0x0131);
    assert!(!store_cpu.maskable_interrupts_inhibited());

    let mut load_bus = TestBus::with_big_endian_program(&[0x4207]); // LDC.L @R2+,SR
    let mut load_cpu = big_endian_cpu();
    load_cpu.set_status_register(0x0121);
    load_cpu.set_register(2, 0x100).unwrap();

    assert!(matches!(
        load_cpu.step(&mut load_bus),
        Err(Sh2Error::Bus(TestBusError { address: 0x100 }))
    ));
    assert_eq!(load_cpu.register(2), Ok(0x100));
    assert_eq!(load_cpu.status_register(), 0x0121);
    assert!(!load_cpu.maskable_interrupts_inhibited());
}

#[test]
fn failed_interrupt_stack_write_requires_reset_before_execution_can_continue() {
    let mut bus = TestBus::with_big_endian_program(&[0x0009; 32]);
    bus.put_be_u32(8, 0x10);
    let mut cpu = big_endian_cpu();
    cpu.set_pc(0x10).unwrap();
    cpu.set_vbr(0);
    cpu.set_status_register(0);
    cpu.set_register(15, 0).unwrap();
    let request = Sh2MaskableInterrupt::new(1, 2).unwrap();

    assert!(matches!(
        cpu.service_maskable_interrupt(&mut bus, request),
        Err(Sh2Error::Bus(TestBusError {
            address: 0xffff_fffc
        }))
    ));
    assert!(cpu.exception_entry_faulted());
    assert_eq!(cpu.pc(), 0x10);
    assert_eq!(cpu.register(15), Ok(0));
    assert!(matches!(
        cpu.step(&mut bus),
        Err(Sh2Error::ExceptionEntryFaulted)
    ));

    cpu.reset(0).unwrap();
    assert!(!cpu.exception_entry_faulted());
    step(&mut cpu, &mut bus);
}

#[test]
fn reset_restores_architecture_state_and_requires_an_even_entry_point() {
    let mut cpu = big_endian_cpu();
    assert_eq!(cpu.status_register(), 0x0000_00f0);
    cpu.set_register(7, 0xfeed_beef).unwrap();
    cpu.set_pr(0x1234_5678);
    cpu.set_gbr(0x1111_2222);
    cpu.set_vbr(0x3333_4444);
    cpu.set_status_register(u32::MAX);
    cpu.reset(0x40).unwrap();

    assert_eq!(cpu.pc(), 0x40);
    assert_eq!(cpu.registers(), &[0; 16]);
    assert_eq!(cpu.pr(), 0);
    assert_eq!(cpu.gbr(), 0);
    assert_eq!(cpu.vbr(), 0);
    assert_eq!(cpu.status_register(), 0x0000_00f0);
    assert_eq!(cpu.instructions_retired(), 0);
    assert_eq!(
        cpu.reset(0x41),
        Err(Sh2ProgramCounterError::Unaligned { pc: 0x41 })
    );
}

#[test]
fn fixed_width_fetch_moves_and_arithmetic_use_signed_immediates() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xe1_7f, // MOV #127,R1
        0xe2_ff, // MOV #-1,R2
        0x31_2c, // ADD R2,R1
        0x31_28, // SUB R2,R1
        0x63_13, // MOV R1,R3
    ]);
    let mut cpu = big_endian_cpu();

    for _ in 0..5 {
        step(&mut cpu, &mut bus);
    }

    assert_eq!(cpu.register(1).unwrap(), 127);
    assert_eq!(cpu.register(2).unwrap(), u32::MAX);
    assert_eq!(cpu.register(3).unwrap(), 127);
    assert_eq!(cpu.pc(), 10);
    assert_eq!(cpu.instructions_retired(), 5);
}

#[test]
fn instruction_fetch_view_covers_opcode_and_following_instruction_words() {
    // SH-2 instructions are fixed-width. The three words below model an opcode followed by
    // additional instruction words so future extension-word decode paths must retain the same
    // fetch boundary instead of falling through to a guest data read.
    let mut bus = SplitViewBus::with_big_endian_instruction_words(&[
        0xe0_20, // MOV #0x20,R0
        0xe1_01, // MOV #1,R1
        0x63_01, // MOV.W @R0,R3
    ]);
    bus.data[0x20] = 0x12;
    bus.data[0x21] = 0x34;
    let mut cpu = big_endian_cpu();

    for _ in 0..3 {
        cpu.step(&mut bus)
            .expect("split-view instruction should retire");
    }

    assert_eq!(cpu.register(1).unwrap(), 1);
    assert_eq!(cpu.register(3).unwrap(), 0x1234);
    assert_eq!(bus.fetch_addresses, vec![0, 1, 2, 3, 4, 5]);
    assert_eq!(bus.data_read_addresses, vec![0x20, 0x21]);
}

#[test]
fn logic_instructions_share_the_status_register_t_bit() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xe0_f0, // MOV #-16,R0
        0xc9_0f, // AND #0x0f,R0
        0xc8_01, // TST #1,R0
        0x01_29, // MOVT R1
        0x00_18, // SETT
        0x02_29, // MOVT R2
        0x00_08, // CLRT
        0x03_29, // MOVT R3
    ]);
    let mut cpu = big_endian_cpu();

    for _ in 0..8 {
        step(&mut cpu, &mut bus);
    }

    assert_eq!(cpu.register(0).unwrap(), 0);
    assert_eq!(cpu.register(1).unwrap(), 1);
    assert_eq!(cpu.register(2).unwrap(), 1);
    assert_eq!(cpu.register(3).unwrap(), 0);
    assert!(!cpu.t());
    assert_eq!(cpu.status_register() & 1, 0);
}

#[test]
fn cmp_gt_uses_signed_register_order_for_the_t_bit() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x30_17, // CMP/GT R1,R0
    ]);
    let mut cpu = big_endian_cpu();

    cpu.set_register(0, 0).unwrap();
    cpu.set_register(1, u32::MAX).unwrap();
    step(&mut cpu, &mut bus);
    assert!(cpu.t(), "zero is greater than signed negative one");
    assert_eq!(cpu.register(0), Ok(0));
    assert_eq!(cpu.register(1), Ok(u32::MAX));

    cpu.reset(0).unwrap();
    cpu.set_register(0, u32::MAX).unwrap();
    cpu.set_register(1, 0).unwrap();
    step(&mut cpu, &mut bus);
    assert!(!cpu.t(), "signed negative one is not greater than zero");

    cpu.reset(0).unwrap();
    cpu.set_register(0, 0x1234_5678).unwrap();
    cpu.set_register(1, 0x1234_5678).unwrap();
    step(&mut cpu, &mut bus);
    assert!(!cpu.t(), "CMP/GT is strict");
}

#[test]
fn cmp_ge_uses_inclusive_signed_register_order_and_only_changes_t() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x3233, // CMP/GE R3,R2
        0x3233, // CMP/GE R3,R2
        0x3233, // CMP/GE R3,R2
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(u32::MAX);

    cpu.set_register(2, u32::MAX).unwrap();
    cpu.set_register(3, 0).unwrap();
    step(&mut cpu, &mut bus);
    assert!(!cpu.t(), "signed negative one is less than zero");
    assert_eq!(cpu.status_register(), 0x0000_03f2);

    cpu.set_register(2, 0).unwrap();
    cpu.set_register(3, u32::MAX).unwrap();
    step(&mut cpu, &mut bus);
    assert!(cpu.t(), "zero is greater than signed negative one");

    cpu.set_register(2, i32::MIN as u32).unwrap();
    cpu.set_register(3, i32::MIN as u32).unwrap();
    step(&mut cpu, &mut bus);
    assert!(cpu.t(), "CMP/GE includes equality");
    assert_eq!(cpu.status_register(), 0x0000_03f3);
    assert_eq!(cpu.register(2), Ok(i32::MIN as u32));
    assert_eq!(cpu.register(3), Ok(i32::MIN as u32));
    assert_eq!(cpu.pc(), 6);
    assert_eq!(cpu.instructions_retired(), 3);
}

#[test]
fn cmp_hi_uses_strict_unsigned_register_order_and_only_changes_t() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x32_36, // CMP/HI R3,R2
        0x32_36, // CMP/HI R3,R2
        0x32_36, // CMP/HI R3,R2
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(u32::MAX);

    cpu.set_register(2, 0).unwrap();
    cpu.set_register(3, 0).unwrap();
    step(&mut cpu, &mut bus);
    assert!(!cpu.t(), "CMP/HI is strict when the operands are equal");
    assert_eq!(cpu.status_register(), 0x0000_03f2);

    cpu.set_register(2, u32::MAX).unwrap();
    cpu.set_register(3, 0).unwrap();
    step(&mut cpu, &mut bus);
    assert!(
        cpu.t(),
        "the comparison treats the register values as unsigned"
    );
    assert_eq!(cpu.status_register(), 0x0000_03f3);

    cpu.set_register(2, 0).unwrap();
    cpu.set_register(3, u32::MAX).unwrap();
    step(&mut cpu, &mut bus);
    assert!(!cpu.t());
    assert_eq!(cpu.status_register(), 0x0000_03f2);
    assert_eq!(cpu.register(2), Ok(0));
    assert_eq!(cpu.register(3), Ok(u32::MAX));
    assert_eq!(cpu.pc(), 6);
    assert_eq!(cpu.instructions_retired(), 3);
}

#[test]
fn cmp_hs_uses_inclusive_unsigned_register_order_and_only_changes_t() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x3232, // CMP/HS R3,R2
        0x3232, // CMP/HS R3,R2
        0x3232, // CMP/HS R3,R2
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(u32::MAX);

    cpu.set_register(2, 0).unwrap();
    cpu.set_register(3, 0).unwrap();
    step(&mut cpu, &mut bus);
    assert!(cpu.t(), "CMP/HS includes equality");
    assert_eq!(cpu.status_register(), 0x0000_03f3);

    cpu.set_register(2, u32::MAX).unwrap();
    cpu.set_register(3, 0).unwrap();
    step(&mut cpu, &mut bus);
    assert!(
        cpu.t(),
        "the comparison treats the register values as unsigned"
    );

    cpu.set_register(2, 0).unwrap();
    cpu.set_register(3, u32::MAX).unwrap();
    step(&mut cpu, &mut bus);
    assert!(!cpu.t());
    assert_eq!(cpu.status_register(), 0x0000_03f2);
    assert_eq!(cpu.register(2), Ok(0));
    assert_eq!(cpu.register(3), Ok(u32::MAX));
    assert_eq!(cpu.pc(), 6);
    assert_eq!(cpu.instructions_retired(), 3);
}

#[test]
fn cmp_hi_is_valid_in_a_delay_slot() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xa0_02, // BRA -> 0x08
        0x32_36, // CMP/HI R3,R2 (delay slot)
        0x00_09, // skipped
        0x00_09, // skipped
        0x00_09, // branch target
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_register(2, u32::MAX).unwrap();
    cpu.set_register(3, 1).unwrap();

    let branch = cpu.step(&mut bus).unwrap();
    assert_eq!(branch.branch_target, Some(8));
    let comparison = cpu.step(&mut bus).unwrap();

    assert!(comparison.was_delay_slot);
    assert!(cpu.t());
    assert_eq!(cpu.register(2), Ok(u32::MAX));
    assert_eq!(cpu.register(3), Ok(1));
    assert_eq!(cpu.pc(), 8);
    assert_eq!(cpu.instructions_retired(), 2);
}

#[test]
fn cmp_pz_and_cmp_pl_use_signed_zero_boundaries_and_only_change_t() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x4111, // CMP/PZ R1
        0x4111, // CMP/PZ R1
        0x4111, // CMP/PZ R1
        0x4215, // CMP/PL R2
        0x4215, // CMP/PL R2
        0x4215, // CMP/PL R2
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(u32::MAX);

    cpu.set_register(1, u32::MAX).unwrap();
    step(&mut cpu, &mut bus);
    assert!(!cpu.t());
    cpu.set_register(1, 0).unwrap();
    step(&mut cpu, &mut bus);
    assert!(cpu.t(), "CMP/PZ includes zero");
    cpu.set_register(1, 1).unwrap();
    step(&mut cpu, &mut bus);
    assert!(cpu.t());

    cpu.set_register(2, u32::MAX).unwrap();
    step(&mut cpu, &mut bus);
    assert!(!cpu.t());
    cpu.set_register(2, 0).unwrap();
    step(&mut cpu, &mut bus);
    assert!(!cpu.t(), "CMP/PL excludes zero");
    cpu.set_register(2, 1).unwrap();
    step(&mut cpu, &mut bus);
    assert!(cpu.t());

    assert_eq!(cpu.status_register(), 0x0000_03f3);
    assert_eq!(cpu.register(1), Ok(1));
    assert_eq!(cpu.register(2), Ok(1));
    assert_eq!(cpu.pc(), 12);
    assert_eq!(cpu.instructions_retired(), 6);
}

#[test]
fn fixed_logical_shifts_cover_both_directions_and_preserve_t() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x4108, // SHLL2 R1
        0x4218, // SHLL8 R2
        0x4328, // SHLL16 R3
        0x4409, // SHLR2 R4
        0x4519, // SHLR8 R5
        0x4629, // SHLR16 R6
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(u32::MAX);
    cpu.set_register(0, 0x0bad_c0de).unwrap();
    for register in 1..=6 {
        cpu.set_register(register, 0x9234_5678).unwrap();
    }

    for _ in 0..6 {
        step(&mut cpu, &mut bus);
    }

    assert_eq!(cpu.register(1), Ok(0x48d1_59e0));
    assert_eq!(cpu.register(2), Ok(0x3456_7800));
    assert_eq!(cpu.register(3), Ok(0x5678_0000));
    assert_eq!(cpu.register(4), Ok(0x248d_159e));
    assert_eq!(cpu.register(5), Ok(0x0092_3456));
    assert_eq!(cpu.register(6), Ok(0x0000_9234));
    assert_eq!(cpu.register(0), Ok(0x0bad_c0de));
    assert_eq!(cpu.status_register(), 0x0000_03f3);
    assert_eq!(cpu.pc(), 12);
    assert_eq!(cpu.instructions_retired(), 6);
}

#[test]
fn single_bit_shifts_write_shifted_bits_to_t_and_preserve_signed_right_shift() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x4100, // SHLL R1
        0x4220, // SHAL R2
        0x4301, // SHLR R3
        0x4421, // SHAR R4
        0x4521, // SHAR R5
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_register(0, 0x0bad_c0de).unwrap();
    cpu.set_register(1, 0x8000_0001).unwrap();
    cpu.set_register(2, 0x4000_0000).unwrap();
    cpu.set_register(3, 0x8000_0001).unwrap();
    cpu.set_register(4, 0x8000_0001).unwrap();
    cpu.set_register(5, 0).unwrap();

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(1), Ok(2));
    assert!(cpu.t());

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(2), Ok(0x8000_0000));
    assert!(!cpu.t(), "SHAL overwrites T with the shifted-out MSB");

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(3), Ok(0x4000_0000));
    assert!(cpu.t());

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(4), Ok(0xc000_0000));
    assert!(cpu.t());

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(5), Ok(0));
    assert!(!cpu.t(), "a zero operand clears T");
    assert_eq!(cpu.register(0), Ok(0x0bad_c0de));
    assert_eq!(cpu.pc(), 10);
    assert_eq!(cpu.instructions_retired(), 5);
}

#[test]
fn single_bit_arithmetic_shift_is_valid_in_a_delay_slot() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xa0_02, // BRA -> 0x08
        0x4121,  // SHAR R1 (delay slot)
        0x00_09, // skipped
        0x00_09, // skipped
        0x00_09, // branch target
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_register(1, 0x8000_0001).unwrap();
    cpu.set_t(false);

    step(&mut cpu, &mut bus);
    let shift = cpu.step(&mut bus).unwrap();

    assert!(shift.was_delay_slot);
    assert_eq!(cpu.register(1), Ok(0xc000_0000));
    assert!(cpu.t());
    assert_eq!(cpu.pc(), 8);
    assert_eq!(cpu.instructions_retired(), 2);
}

#[test]
fn mulu_word_uses_unsigned_low_words_and_only_replaces_macl() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x410a, // LDS R1,MACH
        0x232e, // MULU.W R2,R3
        0x232e, // MULU.W R2,R3
        0x232e, // MULU.W R2,R3
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_status_register(u32::MAX);
    cpu.set_register(1, 0x0bad_c0de).unwrap();
    step(&mut cpu, &mut bus);

    cpu.set_register(2, 0xffff_0000).unwrap();
    cpu.set_register(3, 0x1234_ffff).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.macl(), 0);

    cpu.set_register(2, 0x0000_ffff).unwrap();
    cpu.set_register(3, 0x0000_ffff).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.macl(), 0xfffe_0001);

    cpu.set_register(2, 0xffff_0002).unwrap();
    cpu.set_register(3, 0xabcd_0003).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.macl(), 6);

    assert_eq!(cpu.mach(), 0x0bad_c0de);
    assert_eq!(cpu.register(2), Ok(0xffff_0002));
    assert_eq!(cpu.register(3), Ok(0xabcd_0003));
    assert_eq!(cpu.status_register(), 0x0000_03f3);
    assert_eq!(cpu.pc(), 8);
    assert_eq!(cpu.instructions_retired(), 4);
}

#[test]
fn mulu_word_is_valid_in_a_delay_slot() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xa0_02, // BRA -> 0x08
        0x232e,  // MULU.W R2,R3 (delay slot)
        0x00_09, // skipped
        0x00_09, // skipped
        0x00_09, // branch target
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_register(2, 7).unwrap();
    cpu.set_register(3, 9).unwrap();
    cpu.set_t(true);

    step(&mut cpu, &mut bus);
    let multiplication = cpu.step(&mut bus).unwrap();

    assert!(multiplication.was_delay_slot);
    assert_eq!(cpu.macl(), 63);
    assert_eq!(cpu.register(2), Ok(7));
    assert_eq!(cpu.register(3), Ok(9));
    assert!(cpu.t());
    assert_eq!(cpu.pc(), 8);
    assert_eq!(cpu.instructions_retired(), 2);
}

#[test]
fn direct_loads_and_stores_preserve_endianness_and_sign_extension() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x21_20, // MOV.B R2,@R1
        0x63_10, // MOV.B @R1,R3
        0x21_21, // MOV.W R2,@R1
        0x64_11, // MOV.W @R1,R4
        0x21_22, // MOV.L R2,@R1
        0x65_12, // MOV.L @R1,R5
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_register(1, 0x40).unwrap();
    cpu.set_register(2, 0xffff_ff80).unwrap();

    for _ in 0..6 {
        step(&mut cpu, &mut bus);
    }

    assert_eq!(&bus.bytes[0x40..0x44], &[0xff, 0xff, 0xff, 0x80]);
    assert_eq!(cpu.register(3).unwrap(), 0xffff_ff80);
    assert_eq!(cpu.register(4).unwrap(), 0xffff_ff80);
    assert_eq!(cpu.register(5).unwrap(), 0xffff_ff80);
}

#[test]
fn post_increment_and_pre_decrement_follow_register_alias_rules() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x62_14, // MOV.B @R1+,R2
        0x61_14, // MOV.B @R1+,R1
        0x23_26, // MOV.L R2,@-R3
    ]);
    bus.bytes[0x80] = 0xaa;
    bus.bytes[0x81] = 0xbb;
    let mut cpu = big_endian_cpu();
    cpu.set_register(1, 0x80).unwrap();
    cpu.set_register(3, 0x90).unwrap();

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(2).unwrap(), 0xffff_ffaa);
    assert_eq!(cpu.register(1).unwrap(), 0x81);

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(1).unwrap(), 0xffff_ffbb);

    cpu.set_register(2, 0x1234_5678).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(3).unwrap(), 0x8c);
    assert_eq!(&bus.bytes[0x8c..0x90], &[0x12, 0x34, 0x56, 0x78]);
}

#[test]
fn special_register_direct_transfers_preserve_full_width_values_and_t() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x41_0a, // LDS R1,MACH
        0x42_1a, // LDS R2,MACL
        0x43_2a, // LDS R3,PR
        0x04_0a, // STS MACH,R4
        0x05_1a, // STS MACL,R5
        0x06_2a, // STS PR,R6
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_register(1, 0xdead_beef).unwrap();
    cpu.set_register(2, 0x1234_5678).unwrap();
    cpu.set_register(3, 0x0bad_f00d).unwrap();
    cpu.set_t(true);

    for _ in 0..6 {
        step(&mut cpu, &mut bus);
    }

    assert_eq!(cpu.mach(), 0xdead_beef);
    assert_eq!(cpu.macl(), 0x1234_5678);
    assert_eq!(cpu.pr(), 0x0bad_f00d);
    assert_eq!(cpu.register(4), Ok(0xdead_beef));
    assert_eq!(cpu.register(5), Ok(0x1234_5678));
    assert_eq!(cpu.register(6), Ok(0x0bad_f00d));
    assert!(cpu.t());
    assert_eq!(cpu.pc(), 12);
    assert_eq!(cpu.instructions_retired(), 6);
}

#[test]
fn direct_status_register_load_preserves_only_architecturally_writable_bits() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x410e, // LDC R1,SR
        0x0229, // MOVT R2
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_register(1, u32::MAX).unwrap();

    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);

    assert_eq!(cpu.status_register(), 0x0000_03f3);
    assert_eq!(cpu.register(1), Ok(u32::MAX));
    assert_eq!(cpu.register(2), Ok(1));
    assert_eq!(cpu.pc(), 4);
    assert_eq!(cpu.instructions_retired(), 2);
}

#[test]
fn direct_control_register_transfers_cover_status_global_base_and_vector_base() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x410e, // LDC R1,SR
        0x421e, // LDC R2,GBR
        0x432e, // LDC R3,VBR
        0x0402, // STC SR,R4
        0x0512, // STC GBR,R5
        0x0622, // STC VBR,R6
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_register(1, u32::MAX).unwrap();
    cpu.set_register(2, 0x1234_5678).unwrap();
    cpu.set_register(3, 0x9abc_def0).unwrap();

    for _ in 0..6 {
        step(&mut cpu, &mut bus);
    }

    assert_eq!(cpu.status_register(), 0x0000_03f3);
    assert_eq!(cpu.gbr(), 0x1234_5678);
    assert_eq!(cpu.vbr(), 0x9abc_def0);
    assert_eq!(cpu.register(4), Ok(0x0000_03f3));
    assert_eq!(cpu.register(5), Ok(0x1234_5678));
    assert_eq!(cpu.register(6), Ok(0x9abc_def0));
    assert_eq!(cpu.pc(), 12);
    assert_eq!(cpu.instructions_retired(), 6);
}

#[test]
fn special_register_long_transfers_use_pre_decrement_and_post_increment_addressing() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x41_0a, // LDS R1,MACH
        0x42_1a, // LDS R2,MACL
        0x43_2a, // LDS R3,PR
        0x44_02, // STS.L MACH,@-R4
        0x44_12, // STS.L MACL,@-R4
        0x44_22, // STS.L PR,@-R4
        0x44_26, // LDS.L @R4+,PR
        0x4416,  // LDS.L @R4+,MACL
        0x44_06, // LDS.L @R4+,MACH
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_register(1, 0x1122_3344).unwrap();
    cpu.set_register(2, 0x5566_7788).unwrap();
    cpu.set_register(3, 0x99aa_bbcc).unwrap();
    cpu.set_register(4, 0x80).unwrap();
    cpu.set_t(true);

    for _ in 0..6 {
        step(&mut cpu, &mut bus);
    }

    assert_eq!(cpu.register(4), Ok(0x74));
    assert_eq!(&bus.bytes[0x74..0x78], &[0x99, 0xaa, 0xbb, 0xcc]);
    assert_eq!(&bus.bytes[0x78..0x7c], &[0x55, 0x66, 0x77, 0x88]);
    assert_eq!(&bus.bytes[0x7c..0x80], &[0x11, 0x22, 0x33, 0x44]);

    bus.put_be_u32(0x74, 0x0bad_c0de);
    bus.put_be_u32(0x78, 0x2468_ace0);
    bus.put_be_u32(0x7c, 0xfedc_ba98);
    cpu.set_register(4, 0x74).unwrap();

    for _ in 0..3 {
        step(&mut cpu, &mut bus);
    }

    assert_eq!(cpu.pr(), 0x0bad_c0de);
    assert_eq!(cpu.macl(), 0x2468_ace0);
    assert_eq!(cpu.mach(), 0xfedc_ba98);
    assert_eq!(cpu.register(4), Ok(0x80));
    assert!(cpu.t());
    assert_eq!(cpu.pc(), 18);
    assert_eq!(cpu.instructions_retired(), 9);
}

#[test]
fn special_register_long_transfers_leave_state_intact_when_the_bus_rejects_access() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x41_0a, // LDS R1,MACH
        0x42_1a, // LDS R2,MACL
        0x43_2a, // LDS R3,PR
        0x44_02, // STS.L MACH,@-R4
        0x4416,  // LDS.L @R4+,MACL
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_register(1, 0xdead_beef).unwrap();
    cpu.set_register(2, 0x1234_5678).unwrap();
    cpu.set_register(3, 0x0bad_f00d).unwrap();
    cpu.set_register(4, 0).unwrap();

    for _ in 0..3 {
        step(&mut cpu, &mut bus);
    }

    let store_error = cpu.step(&mut bus).unwrap_err();
    assert!(matches!(
        store_error,
        Sh2Error::Bus(TestBusError {
            address: 0xffff_fffc
        })
    ));
    assert_eq!(cpu.register(4), Ok(0));
    assert_eq!(cpu.mach(), 0xdead_beef);
    assert_eq!(cpu.pc(), 6);
    assert_eq!(cpu.instructions_retired(), 3);

    cpu.set_pc(8).unwrap();
    cpu.set_register(4, RAM_BYTES as u32).unwrap();
    let load_error = cpu.step(&mut bus).unwrap_err();
    assert!(matches!(
        load_error,
        Sh2Error::Bus(TestBusError {
            address
        }) if address == RAM_BYTES as u32
    ));
    assert_eq!(cpu.register(4), Ok(RAM_BYTES as u32));
    assert_eq!(cpu.macl(), 0x1234_5678);
    assert_eq!(cpu.pc(), 8);
    assert_eq!(cpu.instructions_retired(), 3);
}

#[test]
fn pc_relative_and_r0_indexed_moves_use_the_documented_addresses() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x91_06, // MOV.W @(6,PC),R1 -> 0x10
        0xd2_02, // MOV.L @(2,PC),R2 -> 0x0c
        0x03_44, // MOV.B R4,@(R0,R3)
        0x05_3c, // MOV.B @(R0,R3),R5
    ]);
    bus.put_be_u32(0x0c, 0x1234_5678);
    bus.put_be_u16(0x10, 0x8001);
    let mut cpu = big_endian_cpu();
    cpu.set_register(0, 4).unwrap();
    cpu.set_register(3, 0x50).unwrap();
    cpu.set_register(4, 0x0000_0080).unwrap();

    for _ in 0..4 {
        step(&mut cpu, &mut bus);
    }

    assert_eq!(cpu.register(1).unwrap(), 0xffff_8001);
    assert_eq!(cpu.register(2).unwrap(), 0x1234_5678);
    assert_eq!(bus.bytes[0x54], 0x80);
    assert_eq!(cpu.register(5).unwrap(), 0xffff_ff80);
}

#[test]
fn bra_executes_a_delay_slot_before_using_its_latched_target() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xa0_02, // BRA -> 0x08
        0xe1_01, // MOV #1,R1 (delay slot)
        0xe2_09, // skipped
        0x00_09, // skipped
        0xe3_0a, // branch target
    ]);
    let mut cpu = big_endian_cpu();

    let branch = cpu.step(&mut bus).unwrap();
    assert_eq!(branch.next_pc, 2);
    assert_eq!(branch.branch_target, Some(8));
    assert!(cpu.is_in_delay_slot());

    let delay_slot = cpu.step(&mut bus).unwrap();
    assert!(delay_slot.was_delay_slot);
    assert_eq!(cpu.register(1).unwrap(), 1);
    assert_eq!(cpu.pc(), 8);
    assert!(!cpu.is_in_delay_slot());

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(3).unwrap(), 10);
    assert_eq!(cpu.register(2).unwrap(), 0);
}

#[test]
fn register_branch_target_is_captured_before_the_delay_slot_mutates_it() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x01_23, // BRAF R1
        0xe1_00, // MOV #0,R1 (delay slot)
        0x00_09, 0x00_09, 0x00_09, 0x00_09, 0x00_09, // target at 0x0c
    ]);
    let mut cpu = big_endian_cpu();
    cpu.set_register(1, 8).unwrap();

    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);

    assert_eq!(cpu.register(1).unwrap(), 0);
    assert_eq!(cpu.pc(), 12);
}

#[test]
fn subroutine_and_return_use_delay_slots_and_pr() {
    let mut bus = TestBus::with_big_endian_program(&[
        0xb0_02, // BSR -> 0x08
        0x00_09, // call delay slot
        0x00_09, 0x00_09, 0x00_0b, // RTS
        0xe2_07, // return delay slot
    ]);
    let mut cpu = big_endian_cpu();

    step(&mut cpu, &mut bus);
    assert_eq!(cpu.pr(), 4);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.pc(), 8);
    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);

    assert_eq!(cpu.register(2).unwrap(), 7);
    assert_eq!(cpu.pc(), 4);
}

#[test]
fn conditional_and_delay_slot_control_flow_has_explicit_results() {
    let mut bus = TestBus::with_big_endian_program(&[
        0x00_18, // SETT
        0x89_01, // BT -> 0x08
        0xe1_01, // skipped
        0x00_09, // skipped
        0xa0_00, // BRA -> 0x0c
        0xa0_00, // illegal branch in delay slot
    ]);
    let mut cpu = big_endian_cpu();

    step(&mut cpu, &mut bus);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.pc(), 8);
    step(&mut cpu, &mut bus);
    let error = cpu.step(&mut bus).unwrap_err();
    assert!(matches!(
        error,
        Sh2Error::IllegalDelaySlotInstruction {
            pc: 10,
            opcode: 0xa000
        }
    ));
}

#[test]
fn default_data_alignment_policy_rejects_unaligned_word_accesses() {
    let mut bus = TestBus {
        bytes: [0; RAM_BYTES],
    };
    bus.bytes[0] = 0x09;
    bus.bytes[1] = 0x00;
    bus.bytes[2] = 0x11;
    bus.bytes[3] = 0x62; // MOV.W @R1,R2
    let mut cpu = Sh2Cpu::new(Sh2Endianness::Little);

    step(&mut cpu, &mut bus);
    cpu.set_register(1, 1).unwrap();
    let error = cpu.step(&mut bus).unwrap_err();
    assert!(matches!(
        error,
        Sh2Error::AddressMisaligned {
            pc: 2,
            address: 1,
            ..
        }
    ));
}

#[test]
fn bytewise_fallback_policy_allows_explicit_unaligned_data_accesses() {
    let mut bus = TestBus::with_big_endian_program(&[0x8111, 0x2232, 0x6422, 0x6521]);
    let mut cpu = Sh2Cpu::new_with_data_alignment_policy(
        Sh2Endianness::Big,
        Sh2DataAlignmentPolicy::BytewiseFallback,
    );

    cpu.reset(0)
        .expect("aligned reset entry should preserve the explicit data policy");
    assert_eq!(
        cpu.data_alignment_policy(),
        Sh2DataAlignmentPolicy::BytewiseFallback
    );
    cpu.set_register(0, 0x1234).unwrap();
    cpu.set_register(1, 0x13).unwrap();
    cpu.set_register(2, 0x15).unwrap();
    cpu.set_register(3, 0x89ab_cdef).unwrap();

    step(&mut cpu, &mut bus); // MOV.W R0,@(1,R1), where R1 + 2 is 0x15.
    assert_eq!(&bus.bytes[0x15..0x17], &[0x12, 0x34]);

    step(&mut cpu, &mut bus); // MOV.L R3,@R2, where R2 is the unaligned address 0x15.
    assert_eq!(&bus.bytes[0x15..0x19], &[0x89, 0xab, 0xcd, 0xef]);

    step(&mut cpu, &mut bus); // MOV.L @R2,R4
    assert_eq!(cpu.register(4).unwrap(), 0x89ab_cdef);

    step(&mut cpu, &mut bus); // MOV.W @R2,R5
    assert_eq!(cpu.register(5).unwrap(), 0xffff_89ab);
}

#[test]
fn mov_w_r0_at_disp_rn_uses_rn_in_high_nibble() {
    // Opcode 0x81d1 = MOV.W R0,@(1,R13). A prior nibble-swap bug treated this as @(13,R1).
    let mut bus = TestBus::with_big_endian_program(&[0x81d1]);
    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    cpu.reset(0).unwrap();
    cpu.set_register(0, 0x0800).unwrap();
    cpu.set_register(1, 0x40).unwrap();
    cpu.set_register(13, 0x20).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(&bus.bytes[0x22..0x24], &[0x08, 0x00], "must write to R13+2, not R1+26");
    assert_eq!(&bus.bytes[0x5a..0x5c], &[0, 0], "must not write via swapped nibbles (R1+26)");
}

#[test]
fn mov_w_at_disp_rn_r0_uses_rn_in_high_nibble() {
    // Opcode 0x85d1 = MOV.W @(1,R13),R0.
    let mut bus = TestBus::with_big_endian_program(&[0x85d1]);
    bus.bytes[0x22] = 0x12;
    bus.bytes[0x23] = 0x34;
    let mut cpu = Sh2Cpu::new(Sh2Endianness::Big);
    cpu.reset(0).unwrap();
    cpu.set_register(1, 0x40).unwrap();
    cpu.set_register(13, 0x20).unwrap();
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.register(0).unwrap(), 0x0000_1234);
}

