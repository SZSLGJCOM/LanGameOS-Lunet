use lgemu_m68k::{
    Cpu68000Lite, M68kBus, M68kBusAccessDirection, M68kBusAccessKind, M68kBusFaultKind,
    M68kDoubleFaultStage, M68kFunctionCode, M68kStepError, M68kTerminalFaultKind, M68kTransferSize,
};
use std::cell::RefCell;
use std::ops::Range;

const PROGRAM: u32 = 0x100;
const HANDLER: u32 = 0x180;
const STACK_TOP: u32 = 0x300;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BusEvent {
    StackWord(u32),
    StackLong(u32),
    Vector3Read,
}

struct GroupZeroBus {
    bytes: Vec<u8>,
    halted: bool,
    strict_word_alignment: bool,
    fail_stack_writes: bool,
    fail_vector3_read: bool,
    fail_read16_at: Option<u32>,
    fail_read16_detail: String,
    events: RefCell<Vec<BusEvent>>,
}

impl GroupZeroBus {
    fn new() -> Self {
        Self {
            bytes: vec![0; 0x1000],
            halted: false,
            strict_word_alignment: false,
            fail_stack_writes: false,
            fail_vector3_read: false,
            fail_read16_at: None,
            fail_read16_detail: "fixture injected bus read failure".to_owned(),
            events: RefCell::new(Vec::new()),
        }
    }

    fn range(&self, address: u32, bytes: usize) -> Result<Range<usize>, String> {
        let start = usize::try_from(address)
            .map_err(|_| format!("fixture address is not representable: {address:#010x}"))?;
        let end = start
            .checked_add(bytes)
            .ok_or_else(|| format!("fixture address overflow: {address:#010x}"))?;
        if end > self.bytes.len() {
            return Err(format!("fixture address is out of range: {address:#010x}"));
        }
        Ok(start..end)
    }

    fn require_raw_alignment(&self, address: u32) -> Result<(), String> {
        if self.strict_word_alignment && address & 1 != 0 {
            return Err(format!(
                "fixture rejected unaligned word access at {address:#010x}"
            ));
        }
        Ok(())
    }

    fn put16(&mut self, address: u32, value: u16) {
        let range = self.range(address, 2).unwrap();
        self.bytes[range].copy_from_slice(&value.to_be_bytes());
    }

    fn put32(&mut self, address: u32, value: u32) {
        let range = self.range(address, 4).unwrap();
        self.bytes[range].copy_from_slice(&value.to_be_bytes());
    }

    fn peek16(&self, address: u32) -> u16 {
        let range = self.range(address, 2).unwrap();
        u16::from_be_bytes(self.bytes[range].try_into().unwrap())
    }

    fn peek32(&self, address: u32) -> u32 {
        let range = self.range(address, 4).unwrap();
        u32::from_be_bytes(self.bytes[range].try_into().unwrap())
    }

    fn events(&self) -> Vec<BusEvent> {
        self.events.borrow().clone()
    }
}

impl M68kBus for GroupZeroBus {
    fn read8(&self, address: u32) -> Result<u8, String> {
        Ok(self.bytes[self.range(address, 1)?.start])
    }

    fn read16(&self, address: u32) -> Result<u16, String> {
        self.require_raw_alignment(address)?;
        if self.fail_read16_at == Some(address) {
            return Err(self.fail_read16_detail.clone());
        }
        let range = self.range(address, 2)?;
        Ok(u16::from_be_bytes(self.bytes[range].try_into().unwrap()))
    }

    fn read32(&self, address: u32) -> Result<u32, String> {
        self.require_raw_alignment(address)?;
        let range = self.range(address, 4)?;
        Ok(u32::from_be_bytes(self.bytes[range].try_into().unwrap()))
    }

    fn read_instruction16(&self, address: u32) -> Result<u16, String> {
        self.read16(address)
    }

    fn read_exception_vector32(&self, address: u32) -> Result<u32, String> {
        if address == 3 * 4 {
            self.events.borrow_mut().push(BusEvent::Vector3Read);
            if self.fail_vector3_read {
                return Err("fixture injected vector 3 read failure".to_owned());
            }
        }
        self.read32(address)
    }

    fn write8(&mut self, address: u32, value: u8) -> Result<(), String> {
        let index = self.range(address, 1)?.start;
        self.bytes[index] = value;
        Ok(())
    }

    fn write16(&mut self, address: u32, value: u16) -> Result<(), String> {
        self.require_raw_alignment(address)?;
        if self.fail_stack_writes {
            return Err("fixture injected Group-0 stack write failure".to_owned());
        }
        self.events.borrow_mut().push(BusEvent::StackWord(address));
        self.put16(address, value);
        Ok(())
    }

    fn write32(&mut self, address: u32, value: u32) -> Result<(), String> {
        self.require_raw_alignment(address)?;
        if self.fail_stack_writes {
            return Err("fixture injected Group-0 stack write failure".to_owned());
        }
        self.events.borrow_mut().push(BusEvent::StackLong(address));
        self.put32(address, value);
        Ok(())
    }

    fn halt_requested(&self) -> bool {
        self.halted
    }

    fn set_halt_requested(&mut self, halted: bool) {
        self.halted = halted;
    }

    fn raise_irq_pending(&mut self, _level: u8) {}
}

fn bus_with_vector3(handler: u32) -> GroupZeroBus {
    let mut bus = GroupZeroBus::new();
    bus.put32(3 * 4, handler);
    bus
}

fn assert_group_zero_frame(
    bus: &GroupZeroBus,
    expected_ssw: u16,
    expected_fault_address: u32,
    expected_ir: u16,
    expected_sr: u16,
    expected_saved_pc: u32,
) {
    let frame_sp = STACK_TOP - 14;
    assert_eq!(bus.peek16(frame_sp), expected_ssw);
    assert_eq!(bus.peek32(frame_sp + 2), expected_fault_address);
    assert_eq!(bus.peek16(frame_sp + 6), expected_ir);
    assert_eq!(bus.peek16(frame_sp + 8), expected_sr);
    assert_eq!(bus.peek32(frame_sp + 10), expected_saved_pc);
}

#[test]
fn supervisor_instruction_fetch_fault_builds_group_zero_frame_before_vector_read() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x4ed0); // JMP (A0)
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x201;
    cpu.a[7] = STACK_TOP;

    // JMP (A0) takes eight clocks; the faulting fetch then spends the
    // 50-clock address-error sequence.
    assert_eq!(cpu.step_with_group_zero_delivery(&mut bus).unwrap(), 8);
    assert_eq!(cpu.pc, 0x201);
    assert_eq!(cpu.step_with_group_zero_delivery(&mut bus).unwrap(), 50);

    assert_eq!(cpu.pc, HANDLER);
    assert_eq!(cpu.a[7], STACK_TOP - 14);
    assert_group_zero_frame(&bus, 0x0026, 0x201, 0x4ed0, 0x2700, 0x201);
    assert_eq!(
        cpu.last_bus_fault(),
        Some(&lgemu_m68k::M68kBusFault {
            kind: M68kBusFaultKind::AddressError,
            access: lgemu_m68k::M68kBusAccess {
                kind: M68kBusAccessKind::InstructionFetch,
                direction: M68kBusAccessDirection::Read,
                size: M68kTransferSize::Word,
                address: 0x201,
                function_code: M68kFunctionCode::SupervisorProgram,
            },
            detail: "unaligned instruction fetch at 0x00000201".to_owned(),
        })
    );
    assert_eq!(
        bus.events(),
        vec![
            BusEvent::StackWord(STACK_TOP - 14),
            BusEvent::StackLong(STACK_TOP - 12),
            BusEvent::StackWord(STACK_TOP - 8),
            BusEvent::StackWord(STACK_TOP - 6),
            BusEvent::StackLong(STACK_TOP - 4),
            BusEvent::Vector3Read,
        ]
    );
}

#[test]
fn data_word_fault_uses_current_ir_and_step_start_pc() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x3010); // MOVE.W (A0),D0
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x201;
    cpu.a[7] = STACK_TOP;

    // Opcode fetch plus the 50-clock address-error sequence.
    assert_eq!(cpu.step_with_group_zero_delivery(&mut bus).unwrap(), 54);

    // R/W=1, I/N=1, supervisor data function code=5.
    assert_group_zero_frame(&bus, 0x0035, 0x201, 0x3010, 0x2700, PROGRAM);
    assert_eq!(cpu.d[0], 0);
    assert_eq!(cpu.pc, HANDLER);
}

#[test]
fn data_long_write_fault_captures_write_context() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x2080); // MOVE.L D0,(A0)
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x201;
    cpu.a[7] = STACK_TOP;
    cpu.d[0] = 0x1122_3344;

    // Opcode fetch plus the 50-clock address-error sequence.
    assert_eq!(cpu.step_with_group_zero_delivery(&mut bus).unwrap(), 54);

    // R/W=0, I/N=1, supervisor data function code=5.
    assert_group_zero_frame(&bus, 0x0015, 0x201, 0x2080, 0x2700, PROGRAM);
    let fault = cpu.last_bus_fault().unwrap();
    assert_eq!(fault.access.direction, M68kBusAccessDirection::Write);
    assert_eq!(fault.access.size, M68kTransferSize::Long);
}

#[test]
fn user_mode_data_fault_uses_user_data_function_code_and_supervisor_stack() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x3010); // MOVE.W (A0),D0
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.sr = 0;
    cpu.a[7] = 0x280;
    cpu.set_supervisor_stack_pointer(STACK_TOP);
    cpu.a[0] = 0x201;

    // Opcode fetch plus the 50-clock address-error sequence.
    assert_eq!(cpu.step_with_group_zero_delivery(&mut bus).unwrap(), 54);

    // R/W=1, I/N=1, user data function code=1.
    assert_group_zero_frame(&bus, 0x0031, 0x201, 0x3010, 0x0000, PROGRAM);
    assert_eq!(cpu.a[7], STACK_TOP - 14);
    assert_eq!(cpu.user_stack_pointer(), 0x280);
    assert!(cpu.is_supervisor());
}

#[test]
fn handler_discards_group_zero_prefix_before_rte_restores_only_sr_and_pc() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x4ed0); // JMP (A0)
    bus.put16(HANDLER, 0x4e73); // RTE
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x201;
    cpu.a[7] = STACK_TOP;
    cpu.sr = 0x2013;

    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    assert_eq!(cpu.a[7], STACK_TOP - 14);

    // The handler owns the SSW/fault-address/IR prefix. RTE remains the
    // ordinary six-byte SR/PC restore and must not infer a Group-0 format.
    cpu.a[7] = cpu.a[7].wrapping_add(8);
    cpu.step_with_group_zero_delivery(&mut bus).unwrap();

    assert_eq!(cpu.sr, 0x2013);
    assert_eq!(cpu.pc, 0x201);
    assert_eq!(cpu.a[7], STACK_TOP);
}

#[test]
fn group_zero_stack_fault_fails_closed_without_recursing() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x4ed0); // JMP (A0)
    bus.fail_stack_writes = true;
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x201;
    cpu.a[7] = STACK_TOP;

    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    let error = cpu.step_with_group_zero_delivery(&mut bus).unwrap_err();

    assert!(matches!(
        error,
        M68kStepError::DoubleFault(ref fault)
            if fault.stage == M68kDoubleFaultStage::GroupZeroStack
    ));
    assert!(bus.halt_requested());
    assert!(!bus.events().contains(&BusEvent::Vector3Read));
    let legacy_error = cpu.step(&mut bus).unwrap_err();
    assert!(
        legacy_error.contains("double fault while delivering Group-0"),
        "{legacy_error}"
    );
    assert!(matches!(
        cpu.step_with_faults(&mut bus),
        Err(M68kStepError::DoubleFault(ref fault))
            if fault.stage == M68kDoubleFaultStage::GroupZeroStack
    ));
    assert!(matches!(
        cpu.step_with_group_zero_delivery(&mut bus),
        Err(M68kStepError::DoubleFault(ref fault))
            if fault.stage == M68kDoubleFaultStage::GroupZeroStack
    ));
    let wake_error = cpu.wake_stop_with_irq(&mut bus, 7).unwrap_err();
    assert!(wake_error.contains("MC68000 is terminal"), "{wake_error}");
    let autovector_error = cpu.apply_autovector(&mut bus, 7).unwrap_err();
    assert!(
        autovector_error.contains("MC68000 is terminal"),
        "{autovector_error}"
    );
    let try_autovector_error = cpu.try_autovector(&mut bus, 7).unwrap_err();
    assert!(
        try_autovector_error.contains("MC68000 is terminal"),
        "{try_autovector_error}"
    );
    assert!(bus.halt_requested());
}

#[test]
fn group_zero_vector_fault_fails_closed_after_the_completed_frame() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x4ed0); // JMP (A0)
    bus.fail_vector3_read = true;
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x201;
    cpu.a[7] = STACK_TOP;

    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    let error = cpu.step_with_group_zero_delivery(&mut bus).unwrap_err();

    assert!(matches!(
        error,
        M68kStepError::DoubleFault(ref fault)
            if fault.stage == M68kDoubleFaultStage::GroupZeroVector
    ));
    assert!(bus.halt_requested());
    assert_group_zero_frame(&bus, 0x0026, 0x201, 0x4ed0, 0x2700, 0x201);
    assert_eq!(
        bus.events().last().copied(),
        Some(BusEvent::Vector3Read),
        "vector read occurs only after the frame writes"
    );
    let legacy_error = cpu.step(&mut bus).unwrap_err();
    assert!(
        legacy_error.contains("double fault while delivering Group-0"),
        "{legacy_error}"
    );
    assert!(matches!(
        cpu.step_with_faults(&mut bus),
        Err(M68kStepError::DoubleFault(ref fault))
            if fault.stage == M68kDoubleFaultStage::GroupZeroVector
    ));
    assert!(matches!(
        cpu.step_with_group_zero_delivery(&mut bus),
        Err(M68kStepError::DoubleFault(ref fault))
            if fault.stage == M68kDoubleFaultStage::GroupZeroVector
    ));
    let wake_error = cpu.wake_stop_with_irq(&mut bus, 7).unwrap_err();
    assert!(wake_error.contains("MC68000 is terminal"), "{wake_error}");
    assert!(bus.halt_requested());
}

#[test]
fn ordinary_exception_stack_failure_remains_an_explicit_error_boundary() {
    let mut bus = GroupZeroBus::new();
    bus.strict_word_alignment = true;
    bus.put32((24 + 1) * 4, HANDLER);
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[7] = STACK_TOP + 1;

    let error = cpu.apply_autovector(&mut bus, 1).unwrap_err();

    assert!(
        error.contains("fixture rejected unaligned word access"),
        "{error}"
    );
    assert!(!bus.halt_requested());
    assert!(!bus.events().contains(&BusEvent::Vector3Read));
    assert_eq!(cpu.last_bus_fault(), None);
}

#[test]
fn ordinary_backend_failure_is_structured_but_not_delivered_as_group_zero() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x3010); // MOVE.W (A0),D0
    bus.fail_read16_at = Some(0x200);
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x200;
    cpu.a[7] = STACK_TOP;

    let error = cpu.step_with_faults(&mut bus).unwrap_err();

    assert!(matches!(
        error,
        M68kStepError::BusFault(ref fault)
            if fault.kind == M68kBusFaultKind::AccessFailure
                && fault.access.kind == M68kBusAccessKind::Data
                && fault.access.address == 0x200
    ));
    assert!(!bus.halt_requested());
    assert!(!bus.events().contains(&BusEvent::Vector3Read));
}

#[test]
fn instruction_long_extension_failure_keeps_its_long_instruction_context() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x203c); // MOVE.L #imm,D0
    bus.fail_read16_at = Some(PROGRAM + 2);
    bus.fail_read16_detail = "instruction-long sentinel".to_owned();
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[7] = STACK_TOP;

    let error = cpu.step_with_faults(&mut bus).unwrap_err();

    assert!(matches!(
        error,
        M68kStepError::BusFault(ref fault)
            if fault.kind == M68kBusFaultKind::AccessFailure
                && fault.access.kind == M68kBusAccessKind::InstructionExtension
                && fault.access.size == M68kTransferSize::Long
                && fault.access.address == PROGRAM + 2
                && fault.detail == "instruction-long sentinel"
    ));
    assert!(!bus.halt_requested());
    assert!(!bus.events().contains(&BusEvent::Vector3Read));
}

#[test]
fn reset_is_the_only_path_that_clears_a_sticky_group_zero_delivery_failure() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x4ed0); // JMP (A0)
    bus.fail_stack_writes = true;
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x201;
    cpu.a[7] = STACK_TOP;

    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    cpu.step_with_group_zero_delivery(&mut bus).unwrap_err();
    assert!(cpu.group_zero_delivery_failure().is_some());
    assert!(bus.halt_requested());

    bus.fail_stack_writes = false;
    bus.put32(0, STACK_TOP);
    bus.put32(4, PROGRAM + 1);
    assert!(
        cpu.apply_reset_vectors(&mut bus)
            .unwrap_err()
            .contains("unaligned")
    );
    assert!(cpu.group_zero_delivery_failure().is_some());
    assert!(bus.halt_requested());

    bus.put32(4, PROGRAM);
    cpu.apply_reset_vectors(&mut bus).unwrap();

    assert_eq!(cpu.group_zero_delivery_failure(), None);
    assert_eq!(cpu.terminal_fetch_failure(), None);
    assert!(!bus.halt_requested());
    assert_eq!(cpu.pc, PROGRAM);
}

#[test]
fn reset_odd_program_counter_is_sticky_without_group_zero_delivery() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put32(0, STACK_TOP);
    bus.put32(4, PROGRAM + 1);
    let mut cpu = Cpu68000Lite::new(0);

    let error = cpu.apply_reset_vectors(&mut bus).unwrap_err();

    assert!(error.contains("unaligned"), "{error}");
    assert!(matches!(
        cpu.terminal_fetch_failure(),
        Some(fault) if fault.kind == M68kTerminalFaultKind::ResetProgramCounter
    ));
    assert!(bus.halt_requested());
    assert!(matches!(
        cpu.step_with_group_zero_delivery(&mut bus),
        Err(M68kStepError::TerminalFault(ref fault))
            if fault.kind == M68kTerminalFaultKind::ResetProgramCounter
    ));
    assert!(!bus.events().contains(&BusEvent::Vector3Read));
}

#[test]
fn reset_first_fetch_backend_failure_is_sticky_without_group_zero_delivery() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put32(0, STACK_TOP);
    bus.put32(4, PROGRAM);
    bus.fail_read16_at = Some(PROGRAM);
    bus.fail_read16_detail = "reset first-fetch sentinel".to_owned();
    let mut cpu = Cpu68000Lite::new(0);

    cpu.apply_reset_vectors(&mut bus).unwrap();

    assert!(matches!(
        cpu.step_with_group_zero_delivery(&mut bus),
        Err(M68kStepError::TerminalFault(ref fault))
            if fault.kind == M68kTerminalFaultKind::ResetFirstInstructionFetch
                && fault.fault.kind == M68kBusFaultKind::AccessFailure
                && fault.fault.detail == "reset first-fetch sentinel"
    ));
    assert!(bus.halt_requested());
    assert!(!bus.events().contains(&BusEvent::Vector3Read));
}

#[test]
fn reset_first_opcode_data_address_error_remains_an_ordinary_structured_fault() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put32(0, STACK_TOP);
    bus.put32(4, PROGRAM);
    bus.put16(PROGRAM, 0x3010); // MOVE.W (A0),D0
    let mut cpu = Cpu68000Lite::new(0);
    cpu.apply_reset_vectors(&mut bus).unwrap();
    cpu.a[0] = 0x201;

    let error = cpu.step_with_faults(&mut bus).unwrap_err();

    assert!(matches!(
        error,
        M68kStepError::BusFault(ref fault)
            if fault.kind == M68kBusFaultKind::AddressError
                && fault.access.kind == M68kBusAccessKind::Data
                && fault.access.address == 0x201
    ));
    assert_eq!(cpu.terminal_fetch_failure(), None);
    assert!(!bus.halt_requested());
    assert!(!bus.events().contains(&BusEvent::Vector3Read));
}

#[test]
fn reset_first_opcode_extension_failure_remains_an_ordinary_structured_fault() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put32(0, STACK_TOP);
    bus.put32(4, PROGRAM);
    bus.put16(PROGRAM, 0x203c); // MOVE.L #imm,D0
    bus.fail_read16_at = Some(PROGRAM + 2);
    bus.fail_read16_detail = "reset extension sentinel".to_owned();
    let mut cpu = Cpu68000Lite::new(0);
    cpu.apply_reset_vectors(&mut bus).unwrap();

    let error = cpu.step_with_faults(&mut bus).unwrap_err();

    assert!(matches!(
        error,
        M68kStepError::BusFault(ref fault)
            if fault.kind == M68kBusFaultKind::AccessFailure
                && fault.access.kind == M68kBusAccessKind::InstructionExtension
                && fault.access.size == M68kTransferSize::Long
                && fault.access.address == PROGRAM + 2
                && fault.detail == "reset extension sentinel"
    ));
    assert_eq!(cpu.terminal_fetch_failure(), None);
    assert!(!bus.halt_requested());
    assert!(!bus.events().contains(&BusEvent::Vector3Read));
}

#[test]
fn explicit_constructor_odd_entry_remains_an_opt_in_group_zero_fault() {
    let mut bus = bus_with_vector3(HANDLER);
    let mut cpu = Cpu68000Lite::new(PROGRAM + 1);
    cpu.a[7] = STACK_TOP;

    cpu.step_with_group_zero_delivery(&mut bus).unwrap();

    assert_eq!(cpu.pc, HANDLER);
    assert_eq!(cpu.terminal_fetch_failure(), None);
    assert_eq!(cpu.group_zero_delivery_failure(), None);
    assert_group_zero_frame(&bus, 0x0026, PROGRAM + 1, 0, 0x2700, PROGRAM + 1);
}

#[test]
fn group_zero_handler_opcode_success_allows_a_new_data_address_error_delivery() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x4ed0); // JMP (A0)
    bus.put16(HANDLER, 0x3010); // MOVE.W (A0),D0
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x201;
    cpu.a[7] = STACK_TOP;

    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    assert_eq!(cpu.pc, HANDLER);

    cpu.step_with_group_zero_delivery(&mut bus).unwrap();

    let nested_frame_sp = STACK_TOP - 28;
    assert_eq!(cpu.pc, HANDLER);
    assert_eq!(cpu.a[7], nested_frame_sp);
    assert_eq!(bus.peek16(nested_frame_sp), 0x0035);
    assert_eq!(bus.peek16(nested_frame_sp + 6), 0x3010);
    assert_eq!(bus.peek32(nested_frame_sp + 10), HANDLER);
    assert_eq!(cpu.terminal_fetch_failure(), None);
    assert_eq!(cpu.group_zero_delivery_failure(), None);
    assert!(!bus.halt_requested());
    assert_eq!(
        bus.events()
            .iter()
            .filter(|event| matches!(event, BusEvent::Vector3Read))
            .count(),
        2
    );
}

#[test]
fn odd_group_zero_handler_first_fetch_is_sticky_and_does_not_recurse() {
    let mut bus = bus_with_vector3(HANDLER + 1);
    bus.put16(PROGRAM, 0x4ed0); // JMP (A0)
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x201;
    cpu.a[7] = STACK_TOP;

    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    let events_before_handler_fetch = bus.events();

    assert!(matches!(
        cpu.step_with_group_zero_delivery(&mut bus),
        Err(M68kStepError::TerminalFault(ref fault))
            if fault.kind == M68kTerminalFaultKind::GroupZeroHandlerFirstFetch
                && fault.fault.kind == M68kBusFaultKind::AddressError
                && fault.fault.access.address == HANDLER + 1
    ));
    assert!(bus.halt_requested());
    assert_eq!(bus.events(), events_before_handler_fetch);
    assert!(matches!(
        cpu.step_with_faults(&mut bus),
        Err(M68kStepError::TerminalFault(ref fault))
            if fault.kind == M68kTerminalFaultKind::GroupZeroHandlerFirstFetch
    ));
}

#[test]
fn group_zero_handler_backend_first_fetch_failure_is_sticky() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x4ed0); // JMP (A0)
    bus.fail_read16_at = Some(HANDLER);
    bus.fail_read16_detail = "handler fetch sentinel".to_owned();
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x201;
    cpu.a[7] = STACK_TOP;

    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    let events_before_handler_fetch = bus.events();

    assert!(matches!(
        cpu.step_with_group_zero_delivery(&mut bus),
        Err(M68kStepError::TerminalFault(ref fault))
            if fault.kind == M68kTerminalFaultKind::GroupZeroHandlerFirstFetch
                && fault.fault.kind == M68kBusFaultKind::AccessFailure
                && fault.fault.detail == "handler fetch sentinel"
    ));
    assert!(bus.halt_requested());
    assert_eq!(bus.events(), events_before_handler_fetch);
}

#[test]
fn zero_group_zero_vector_target_is_a_normal_handler_address() {
    let mut bus = bus_with_vector3(0);
    bus.put16(0, 0x4e71); // NOP at the vector target.
    bus.put16(PROGRAM, 0x4ed0); // JMP (A0)
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x201;
    cpu.a[7] = STACK_TOP;

    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    assert_eq!(cpu.pc, 0);
    assert!(!bus.halt_requested());

    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    assert_eq!(cpu.pc, 2);
    assert_eq!(cpu.terminal_fetch_failure(), None);
    assert_eq!(cpu.group_zero_delivery_failure(), None);
}

#[test]
fn odd_supervisor_stack_pointer_fails_before_a_permissive_bus_frame_write() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x4ed0); // JMP (A0)
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x201;
    cpu.a[7] = STACK_TOP + 1;

    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    let error = cpu.step_with_group_zero_delivery(&mut bus).unwrap_err();

    assert!(matches!(
        error,
        M68kStepError::DoubleFault(ref fault)
            if fault.stage == M68kDoubleFaultStage::GroupZeroStack
                && fault.detail.contains("unaligned Group-0 supervisor stack frame")
    ));
    assert!(bus.halt_requested());
    assert!(
        bus.events().is_empty(),
        "the core must reject odd SSP before any permissive-bus frame write"
    );
}

#[test]
fn ordinary_exception_faults_are_labeled_with_supervisor_function_code() {
    let mut bus = GroupZeroBus::new();
    bus.strict_word_alignment = true;
    bus.put16(PROGRAM, 0x4e40); // TRAP #0
    bus.put32(32 * 4, HANDLER);
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.sr = 0;
    cpu.a[7] = 0x280;
    cpu.set_supervisor_stack_pointer(STACK_TOP + 1);

    let error = cpu.step_with_faults(&mut bus).unwrap_err();

    assert!(matches!(
        error,
        M68kStepError::BusFault(ref fault)
            if fault.kind == M68kBusFaultKind::AddressError
                && fault.access.kind == M68kBusAccessKind::Data
                && fault.access.direction == M68kBusAccessDirection::Write
                && fault.access.function_code == M68kFunctionCode::SupervisorData
    ));
    assert!(!bus.halt_requested());
    assert!(!bus.events().contains(&BusEvent::Vector3Read));
}

#[test]
fn legacy_step_preserves_the_exact_backend_error_detail() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x3010); // MOVE.W (A0),D0
    bus.fail_read16_at = Some(0x200);
    bus.fail_read16_detail = "legacy surface sentinel: keep every byte".to_owned();
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x200;
    cpu.a[7] = STACK_TOP;

    assert_eq!(
        cpu.step(&mut bus).unwrap_err(),
        "legacy surface sentinel: keep every byte"
    );
}

#[test]
fn sticky_group_zero_failure_survives_a_serde_round_trip_until_reset() {
    let mut bus = bus_with_vector3(HANDLER);
    bus.put16(PROGRAM, 0x4ed0); // JMP (A0)
    bus.fail_stack_writes = true;
    let mut cpu = Cpu68000Lite::new(PROGRAM);
    cpu.a[0] = 0x201;
    cpu.a[7] = STACK_TOP;

    cpu.step_with_group_zero_delivery(&mut bus).unwrap();
    cpu.step_with_group_zero_delivery(&mut bus).unwrap_err();
    let encoded = serde_json::to_string(&cpu).unwrap();
    let mut restored: Cpu68000Lite = serde_json::from_str(&encoded).unwrap();

    assert!(matches!(
        restored.step_with_faults(&mut bus),
        Err(M68kStepError::DoubleFault(ref fault))
            if fault.stage == M68kDoubleFaultStage::GroupZeroStack
    ));
    assert!(bus.halt_requested());

    bus.fail_stack_writes = false;
    bus.put32(0, STACK_TOP);
    bus.put32(4, PROGRAM);
    restored.apply_reset_vectors(&mut bus).unwrap();
    assert_eq!(restored.group_zero_delivery_failure(), None);
    assert!(!bus.halt_requested());
}

#[test]
fn serde_defaults_accept_snapshots_that_predate_terminal_fields() {
    let cpu = Cpu68000Lite::new(PROGRAM);
    let mut snapshot = serde_json::to_value(cpu).unwrap();
    let object = snapshot.as_object_mut().unwrap();
    for field in [
        "instruction_register",
        "group_zero_delivery_failure",
        "initial_instruction_fetch_pending",
        "group_zero_handler_first_fetch_pending",
        "terminal_fetch_failure",
    ] {
        object.remove(field);
    }

    let restored: Cpu68000Lite = serde_json::from_value(snapshot).unwrap();
    assert_eq!(restored.group_zero_delivery_failure(), None);
    assert_eq!(restored.terminal_fetch_failure(), None);
}
