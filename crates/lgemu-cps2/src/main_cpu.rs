//! CPS-2-specific integration of the repository's locked `r68k` MC68000 core.
//!
//! The CPU owns the board bus so every fetch retains the 68000 function code.
//! Program-space reads select the prepared opcode image, while data-space reads
//! select the original program/data image and MMIO map. This is particularly
//! important for reset (program space) versus ordinary exception vectors (data
//! space).

#[path = "main_cpu_state.rs"]
pub(crate) mod state;

use crate::bus::Cps2Bus;
use r68k::cpu::{Callbacks, ConfiguredCore, Core, Cycles, Exception, ProcessingState};
use r68k::interrupts::{AutoInterruptController, InterruptController};

const VALID_PENDING_IRQ_MASK: u8 = 0x7f;

#[derive(Default)]
struct Cps2AutoInterruptController {
    controller: AutoInterruptController,
    pending_mask: u8,
}

impl Cps2AutoInterruptController {
    fn request_interrupt(&mut self, level: u8) {
        debug_assert!((1..=7).contains(&level));
        self.controller.request_interrupt(level);
        self.pending_mask |= 1 << (level - 1);
    }

    const fn pending_mask(&self) -> u8 {
        self.pending_mask
    }

    fn restore_pending_mask(&mut self, pending_mask: u8) {
        debug_assert_eq!(pending_mask & !VALID_PENDING_IRQ_MASK, 0);
        self.controller = AutoInterruptController::new();
        self.pending_mask = 0;
        for level in 1..=7 {
            if pending_mask & (1 << (level - 1)) != 0 {
                self.request_interrupt(level);
            }
        }
    }
}

impl InterruptController for Cps2AutoInterruptController {
    fn reset_external_devices(&mut self) {
        self.controller.reset_external_devices();
        self.pending_mask = 0;
    }

    fn highest_priority(&self) -> u8 {
        self.controller.highest_priority()
    }

    fn acknowledge_interrupt(&mut self, priority: u8) -> Option<u8> {
        let vector = self.controller.acknowledge_interrupt(priority);
        self.pending_mask &= !(1 << (priority - 1));
        vector
    }
}

/// Main-CPU facts captured before one execution step, consumed by the
/// research ledger once the step has run.
#[cfg(test)]
#[derive(Clone, Copy)]
struct ResearchStepOrigin {
    before_status_register: u16,
    program_counter: u32,
    preceding_instruction: Option<Cps2MainCpuInstructionTrace>,
    stack_pointer_before: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Cps2MainCpuInstructionTrace {
    pub(crate) program_counter: u32,
    pub(crate) next_fetch_target: u32,
    #[cfg(test)]
    pub(crate) semantics: Cps2ResearchInstructionSemantics,
    /// The post-decrement low word of DBcc's selected data register.  This
    /// lets the local research diagnostics distinguish a progressing delay
    /// loop from a counter that is repeatedly reloaded without retaining an
    /// opcode or program operand.
    #[cfg(test)]
    pub(crate) decrement_and_branch_counter_low_word: Option<u16>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Cps2MainCpuStep {
    pub(crate) cycles: u32,
    pub(crate) instruction_executed: bool,
}

#[cfg(test)]
const RTE_OPCODE: u16 = 0x4e73;
#[cfg(test)]
const STOP_OPCODE: u16 = 0x4e72;
#[cfg(test)]
const MOVE_TO_STATUS_REGISTER_MASK: u16 = 0xffc0;
#[cfg(test)]
const MOVE_TO_STATUS_REGISTER_OPCODE: u16 = 0x46c0;
#[cfg(test)]
const ORI_TO_STATUS_REGISTER_OPCODE: u16 = 0x007c;
#[cfg(test)]
const ANDI_TO_STATUS_REGISTER_OPCODE: u16 = 0x027c;
#[cfg(test)]
const EORI_TO_STATUS_REGISTER_OPCODE: u16 = 0x0a7c;

/// Redacted reason class for a status-register IPL transition. No opcode
/// value is retained or exposed; the categories are only for diagnosing the
/// boundary between ordinary 68000 execution and board interrupt delivery.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Cps2ResearchIplTransitionSource {
    MoveToStatusRegister,
    ImmediateStatusRegisterOperation,
    ReturnFromException,
    Stop,
    OtherInstruction,
    InterruptAcknowledge,
}

/// Redacted control-flow category used only to relate a status-register write
/// to its immediately preceding guest control transfer.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Cps2ResearchInstructionSemantics {
    Branch,
    BranchToSubroutine,
    DecrementAndBranch,
    Jump,
    JumpToSubroutine,
    ReturnFromSubroutine,
    ReturnFromException,
    Stop,
    Trap,
    MoveToStatusRegister,
    Other,
}

/// Redacted effective-address category for MOVE <ea>,SR. It never retains an
/// immediate word, ROM address, or memory contents.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Cps2ResearchMoveToStatusOperand {
    DataRegister(u8),
    AddressIndirect(u8),
    AddressPostIncrement(u8),
    AddressPreDecrement(u8),
    AddressDisplacement(u8),
    AddressIndex(u8),
    AbsoluteWord,
    AbsoluteLong,
    ProgramCounterDisplacement,
    ProgramCounterIndex,
    Immediate,
    Invalid,
}

/// Redacted category for a CPU exception that can create the six-byte 68000
/// stack frame later consumed by RTE. It intentionally retains neither guest
/// instruction words nor frame contents.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Cps2ResearchExceptionKind {
    AddressError,
    IllegalInstruction,
    Trap,
    PrivilegeViolation,
    UnimplementedInstruction,
    Interrupt,
}

/// One bounded, redacted IPL transition. Program counters identify the guest
/// control-flow location without retaining any guest instruction or ROM byte.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Cps2ResearchIplTransition {
    pub(crate) source: Cps2ResearchIplTransitionSource,
    pub(crate) move_to_status_operand: Option<Cps2ResearchMoveToStatusOperand>,
    pub(crate) interrupt_level: Option<u8>,
    pub(crate) before_status_register: u16,
    pub(crate) after_status_register: u16,
    pub(crate) program_counter: u32,
    pub(crate) next_fetch_target: u32,
    pub(crate) preceding_instruction: Option<Cps2MainCpuInstructionTrace>,
    pub(crate) exception_observed: bool,
    pub(crate) rte_frame_before: Option<Cps2ResearchExceptionFrameFacts>,
    pub(crate) stack_pointer_delta: i32,
}

/// The two architectural fields of a 68000 group-1/group-2 frame. These are
/// execution state, not guest bytes, and are captured only around a recorded
/// exception or RTE boundary.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Cps2ResearchExceptionFrameFacts {
    pub(crate) saved_status_register: u16,
    pub(crate) return_target: u32,
}

/// One bounded, redacted exception-frame event. The paired PC locations make
/// the vector-to-handler transition observable without retaining code bytes.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Cps2ResearchExceptionEvent {
    pub(crate) kind: Cps2ResearchExceptionKind,
    pub(crate) interrupt_level: Option<u8>,
    pub(crate) before_status_register: u16,
    pub(crate) after_status_register: u16,
    pub(crate) program_counter: u32,
    pub(crate) next_fetch_target: u32,
    pub(crate) preceding_instruction: Option<Cps2MainCpuInstructionTrace>,
    pub(crate) exception_frame: Option<Cps2ResearchExceptionFrameFacts>,
    pub(crate) stack_pointer_delta: i32,
}

/// A bounded post-privilege-fault instruction sample. It is used only to
/// identify whether the guest reaches STOP, a control-flow loop, or input
/// polling after the exception handler transfers control.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Cps2ResearchPostPrivilegeInstruction {
    pub(crate) trace: Cps2MainCpuInstructionTrace,
    pub(crate) status_register: u16,
}

/// Test-only aggregate of IRQ delivery gates. It retains no guest addresses,
/// instructions, stack contents, or timing trace; it only records whether an
/// already requested autovector was masked or reached the core's interrupt
/// acknowledgement boundary.
#[cfg(test)]
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Cps2ResearchInterruptDeliveryLedger {
    requested_by_level: [u64; 8],
    masked_by_level: [u64; 8],
    acknowledged_by_level: [u64; 8],
    requested_mask_histogram: [[u64; 8]; 8],
    ipl_transitions: Vec<Cps2ResearchIplTransition>,
    first_ipl2_to_ipl6: Option<Cps2ResearchIplTransition>,
    first_transition_to_ipl6: Option<Cps2ResearchIplTransition>,
    first_lower_ipl_to_ipl6: Option<Cps2ResearchIplTransition>,
    first_transition_to_ipl0: Option<Cps2ResearchIplTransition>,
    first_nonreset_transition_to_ipl0: Option<Cps2ResearchIplTransition>,
    first_transition_from_ipl2: Option<Cps2ResearchIplTransition>,
    first_ipl6_to_ipl0: Option<Cps2ResearchIplTransition>,
    first_irq2_acknowledgement: Option<Cps2ResearchIplTransition>,
    first_non_interrupt_exception: Option<Cps2ResearchExceptionEvent>,
    first_trap_exception: Option<Cps2ResearchExceptionEvent>,
    first_privilege_violation: Option<Cps2ResearchExceptionEvent>,
    first_irq2_exception: Option<Cps2ResearchExceptionEvent>,
    post_first_privilege_instructions: Vec<Cps2ResearchPostPrivilegeInstruction>,
    first_post_privilege_dbcc_termination: Option<Cps2ResearchPostPrivilegeInstruction>,
    post_first_privilege_dbcc_terminations: Vec<Cps2ResearchPostPrivilegeInstruction>,
    post_first_privilege_dbcc_termination_instructions: Vec<Cps2ResearchPostPrivilegeInstruction>,
    post_first_privilege_exceptions: Vec<Cps2ResearchExceptionEvent>,
    capture_post_first_privilege_instructions: bool,
    capture_post_first_privilege_dbcc_termination_instructions: bool,
    input_reads_at_first_privilege: Option<[u64; 3]>,
}

#[cfg(test)]
impl Cps2ResearchInterruptDeliveryLedger {
    fn record_request(&mut self, level: u8, interrupt_mask: u8, accepted: bool) {
        let level_index = usize::from(level);
        let mask_index = usize::from(interrupt_mask);
        self.requested_by_level[level_index] =
            self.requested_by_level[level_index].saturating_add(1);
        self.requested_mask_histogram[level_index][mask_index] =
            self.requested_mask_histogram[level_index][mask_index].saturating_add(1);
        if !accepted {
            self.masked_by_level[level_index] = self.masked_by_level[level_index].saturating_add(1);
        }
    }

    fn record_acknowledgement(&mut self, level: u8) {
        let level_index = usize::from(level);
        self.acknowledged_by_level[level_index] =
            self.acknowledged_by_level[level_index].saturating_add(1);
    }

    fn record_ipl_transition(&mut self, transition: Cps2ResearchIplTransition) {
        let before_ipl = interrupt_priority_level(transition.before_status_register);
        let after_ipl = interrupt_priority_level(transition.after_status_register);
        if before_ipl == 2 && after_ipl == 6 && self.first_ipl2_to_ipl6.is_none() {
            self.first_ipl2_to_ipl6 = Some(transition);
        }
        if after_ipl == 6 && self.first_transition_to_ipl6.is_none() {
            self.first_transition_to_ipl6 = Some(transition);
        }
        if before_ipl < 6 && after_ipl == 6 && self.first_lower_ipl_to_ipl6.is_none() {
            self.first_lower_ipl_to_ipl6 = Some(transition);
        }
        if after_ipl == 0 && self.first_transition_to_ipl0.is_none() {
            self.first_transition_to_ipl0 = Some(transition);
        }
        if before_ipl != 7 && after_ipl == 0 && self.first_nonreset_transition_to_ipl0.is_none() {
            self.first_nonreset_transition_to_ipl0 = Some(transition);
        }
        if before_ipl == 6 && after_ipl == 0 && self.first_ipl6_to_ipl0.is_none() {
            self.first_ipl6_to_ipl0 = Some(transition);
        }
        if before_ipl == 2 && self.first_transition_from_ipl2.is_none() {
            self.first_transition_from_ipl2 = Some(transition);
        }
        if transition.source == Cps2ResearchIplTransitionSource::InterruptAcknowledge
            && transition.interrupt_level == Some(2)
            && self.first_irq2_acknowledgement.is_none()
        {
            self.first_irq2_acknowledgement = Some(transition);
        }
        const TRANSITION_LIMIT: usize = 64;
        if self.ipl_transitions.len() < TRANSITION_LIMIT {
            self.ipl_transitions.push(transition);
        }
    }

    fn record_exception_event(
        &mut self,
        event: Cps2ResearchExceptionEvent,
        input_read_counts: [u64; 3],
    ) -> bool {
        let mut started_post_privilege_capture = false;
        let is_first_privilege_violation = event.kind
            == Cps2ResearchExceptionKind::PrivilegeViolation
            && self.first_privilege_violation.is_none();
        if event.kind != Cps2ResearchExceptionKind::Interrupt
            && self.first_non_interrupt_exception.is_none()
        {
            self.first_non_interrupt_exception = Some(event);
        }
        if event.kind == Cps2ResearchExceptionKind::Trap && self.first_trap_exception.is_none() {
            self.first_trap_exception = Some(event);
        }
        if is_first_privilege_violation {
            self.first_privilege_violation = Some(event);
            self.input_reads_at_first_privilege = Some(input_read_counts);
            self.capture_post_first_privilege_instructions = true;
            started_post_privilege_capture = true;
        }
        if event.kind == Cps2ResearchExceptionKind::Interrupt
            && event.interrupt_level == Some(2)
            && self.first_irq2_exception.is_none()
        {
            self.first_irq2_exception = Some(event);
        }
        // Keep a bounded exception summary after the initial privilege fault
        // even once the instruction sample is complete. Startup code can span
        // several finite delay loops before its next exception boundary.
        if self.input_reads_at_first_privilege.is_some() && !is_first_privilege_violation {
            const EXCEPTION_LIMIT: usize = 64;
            if self.post_first_privilege_exceptions.len() < EXCEPTION_LIMIT {
                self.post_first_privilege_exceptions.push(event);
            }
        }
        started_post_privilege_capture
    }

    fn record_post_first_privilege_instruction(
        &mut self,
        instruction: Cps2ResearchPostPrivilegeInstruction,
    ) -> bool {
        // Some authentic CPS-2 startup handlers perform a finite DBcc delay
        // before reaching their next observable device or interrupt boundary.
        // Keep the diagnostic bounded, but span that delay so it can be
        // distinguished from a counter-reload loop.
        const INSTRUCTION_LIMIT: usize = 8_192;
        const DBCC_TERMINATION_EVENT_LIMIT: usize = 16;
        const DBCC_TERMINATION_INSTRUCTION_LIMIT: usize = 64;
        let capture_dbcc_terminations = self.input_reads_at_first_privilege.is_some()
            && self.post_first_privilege_dbcc_terminations.len() < DBCC_TERMINATION_EVENT_LIMIT;
        if !self.capture_post_first_privilege_instructions
            && !self.capture_post_first_privilege_dbcc_termination_instructions
            && !capture_dbcc_terminations
        {
            return false;
        }
        if self.post_first_privilege_instructions.len() < INSTRUCTION_LIMIT {
            self.post_first_privilege_instructions.push(instruction);
        }
        if self.first_post_privilege_dbcc_termination.is_none()
            && instruction.trace.semantics == Cps2ResearchInstructionSemantics::DecrementAndBranch
            && instruction.trace.next_fetch_target
                == instruction.trace.program_counter.wrapping_add(4)
        {
            self.first_post_privilege_dbcc_termination = Some(instruction);
            self.capture_post_first_privilege_dbcc_termination_instructions = true;
        }
        if instruction.trace.semantics == Cps2ResearchInstructionSemantics::DecrementAndBranch
            && instruction.trace.next_fetch_target
                == instruction.trace.program_counter.wrapping_add(4)
            && self.post_first_privilege_dbcc_terminations.len() < DBCC_TERMINATION_EVENT_LIMIT
        {
            self.post_first_privilege_dbcc_terminations
                .push(instruction);
        }
        if self.capture_post_first_privilege_dbcc_termination_instructions
            && self
                .post_first_privilege_dbcc_termination_instructions
                .len()
                < DBCC_TERMINATION_INSTRUCTION_LIMIT
        {
            self.post_first_privilege_dbcc_termination_instructions
                .push(instruction);
        }
        let primary_capture_completed = self.capture_post_first_privilege_instructions
            && self.post_first_privilege_instructions.len() == INSTRUCTION_LIMIT;
        if primary_capture_completed {
            self.capture_post_first_privilege_instructions = false;
        }
        if self.capture_post_first_privilege_dbcc_termination_instructions
            && self
                .post_first_privilege_dbcc_termination_instructions
                .len()
                == DBCC_TERMINATION_INSTRUCTION_LIMIT
        {
            self.capture_post_first_privilege_dbcc_termination_instructions = false;
        }
        primary_capture_completed
    }

    pub(crate) const fn requested_by_level(&self, level: u8) -> u64 {
        self.requested_by_level[level as usize]
    }

    pub(crate) const fn masked_by_level(&self, level: u8) -> u64 {
        self.masked_by_level[level as usize]
    }

    pub(crate) const fn acknowledged_by_level(&self, level: u8) -> u64 {
        self.acknowledged_by_level[level as usize]
    }

    pub(crate) const fn requested_mask_histogram(&self, level: u8) -> [u64; 8] {
        self.requested_mask_histogram[level as usize]
    }

    pub(crate) fn ipl_transitions(&self) -> &[Cps2ResearchIplTransition] {
        &self.ipl_transitions
    }

    pub(crate) const fn first_ipl2_to_ipl6(&self) -> Option<Cps2ResearchIplTransition> {
        self.first_ipl2_to_ipl6
    }

    pub(crate) const fn first_transition_to_ipl6(&self) -> Option<Cps2ResearchIplTransition> {
        self.first_transition_to_ipl6
    }

    pub(crate) const fn first_lower_ipl_to_ipl6(&self) -> Option<Cps2ResearchIplTransition> {
        self.first_lower_ipl_to_ipl6
    }

    pub(crate) const fn first_transition_to_ipl0(&self) -> Option<Cps2ResearchIplTransition> {
        self.first_transition_to_ipl0
    }

    pub(crate) const fn first_nonreset_transition_to_ipl0(
        &self,
    ) -> Option<Cps2ResearchIplTransition> {
        self.first_nonreset_transition_to_ipl0
    }

    pub(crate) const fn first_ipl6_to_ipl0(&self) -> Option<Cps2ResearchIplTransition> {
        self.first_ipl6_to_ipl0
    }

    pub(crate) const fn first_transition_from_ipl2(&self) -> Option<Cps2ResearchIplTransition> {
        self.first_transition_from_ipl2
    }

    pub(crate) const fn first_irq2_acknowledgement(&self) -> Option<Cps2ResearchIplTransition> {
        self.first_irq2_acknowledgement
    }

    pub(crate) const fn first_non_interrupt_exception(&self) -> Option<Cps2ResearchExceptionEvent> {
        self.first_non_interrupt_exception
    }

    pub(crate) const fn first_trap_exception(&self) -> Option<Cps2ResearchExceptionEvent> {
        self.first_trap_exception
    }

    pub(crate) const fn first_privilege_violation(&self) -> Option<Cps2ResearchExceptionEvent> {
        self.first_privilege_violation
    }

    pub(crate) const fn first_irq2_exception(&self) -> Option<Cps2ResearchExceptionEvent> {
        self.first_irq2_exception
    }

    pub(crate) fn post_first_privilege_instructions(
        &self,
    ) -> &[Cps2ResearchPostPrivilegeInstruction] {
        &self.post_first_privilege_instructions
    }

    pub(crate) const fn first_post_privilege_dbcc_termination(
        &self,
    ) -> Option<Cps2ResearchPostPrivilegeInstruction> {
        self.first_post_privilege_dbcc_termination
    }

    pub(crate) fn post_first_privilege_dbcc_terminations(
        &self,
    ) -> &[Cps2ResearchPostPrivilegeInstruction] {
        &self.post_first_privilege_dbcc_terminations
    }

    pub(crate) fn post_first_privilege_dbcc_termination_instructions(
        &self,
    ) -> &[Cps2ResearchPostPrivilegeInstruction] {
        &self.post_first_privilege_dbcc_termination_instructions
    }

    pub(crate) fn post_first_privilege_exceptions(&self) -> &[Cps2ResearchExceptionEvent] {
        &self.post_first_privilege_exceptions
    }

    pub(crate) const fn input_reads_at_first_privilege(&self) -> Option<[u64; 3]> {
        self.input_reads_at_first_privilege
    }
}

#[derive(Default)]
struct Cps2ExceptionObserver {
    exception: Option<Exception>,
}

impl Callbacks for Cps2ExceptionObserver {
    fn exception_callback(
        &mut self,
        _core: &mut impl Core,
        exception: Exception,
    ) -> r68k::cpu::Result<Cycles> {
        self.exception = Some(exception);
        Err(exception)
    }
}

pub(crate) struct Cps2MainCpu {
    core: ConfiguredCore<Cps2AutoInterruptController, Cps2Bus>,
    last_instruction: Option<Cps2MainCpuInstructionTrace>,
    group_zero_origin: Option<u32>,
    #[cfg(test)]
    interrupt_delivery_ledger: Cps2ResearchInterruptDeliveryLedger,
}

impl Cps2MainCpu {
    pub(crate) fn new(bus: Cps2Bus) -> Self {
        let mut core = ConfiguredCore::new_with(0, Cps2AutoInterruptController::default(), bus);
        core.int_ctrl.reset_external_devices();
        core.irq_level = 0;
        // `r68k` performs both reset-vector reads as supervisor-program
        // accesses. The CPS-2 AddressBus therefore selects the opcode view.
        core.reset();
        Self {
            core,
            last_instruction: None,
            group_zero_origin: None,
            #[cfg(test)]
            interrupt_delivery_ledger: Cps2ResearchInterruptDeliveryLedger::default(),
        }
    }

    pub(crate) const fn pc(&self) -> u32 {
        self.core.pc
    }

    pub(crate) const fn status_register(&self) -> u16 {
        let zero = if self.core.not_z_flag == 0 { 0x0004 } else { 0 };
        ((self.core.s_flag << 11)
            | self.core.int_mask
            | ((self.core.x_flag & 0x100) >> 4)
            | ((self.core.n_flag & 0x80) >> 4)
            | zero
            | ((self.core.v_flag & 0x80) >> 6)
            | ((self.core.c_flag & 0x100) >> 8)) as u16
    }

    pub(crate) const fn pending_irq_mask(&self) -> u8 {
        self.core.int_ctrl.pending_mask()
    }

    pub(crate) const fn is_stopped(&self) -> bool {
        matches!(self.core.processing_state, ProcessingState::Stopped)
    }

    pub(crate) const fn is_halted(&self) -> bool {
        matches!(self.core.processing_state, ProcessingState::Halted)
    }

    pub(crate) const fn bus(&self) -> &Cps2Bus {
        &self.core.mem
    }

    pub(crate) fn bus_mut(&mut self) -> &mut Cps2Bus {
        &mut self.core.mem
    }

    pub(crate) const fn last_instruction(&self) -> Option<Cps2MainCpuInstructionTrace> {
        self.last_instruction
    }

    #[cfg(test)]
    pub(crate) const fn interrupt_delivery_ledger(&self) -> &Cps2ResearchInterruptDeliveryLedger {
        &self.interrupt_delivery_ledger
    }

    pub(crate) fn step(&mut self) -> Result<Cps2MainCpuStep, String> {
        if self.is_halted() {
            return Err("r68k CPS-2 main CPU is in a terminal halted state".to_owned());
        }
        if self.is_stopped() {
            return Err("r68k CPS-2 main CPU cannot step while stopped".to_owned());
        }

        let instruction_pc = self.core.pc;
        #[cfg(test)]
        let instruction_opcode = self.core.mem.read_opcode16(instruction_pc).ok();
        #[cfg(test)]
        let origin = self.research_step_origin(instruction_pc);
        #[cfg(test)]
        let rte_frame_before = instruction_opcode
            .filter(|&opcode| opcode == RTE_OPCODE)
            .and_then(|_| self.research_exception_frame_facts());
        let mut observer = Cps2ExceptionObserver::default();
        let cycles = self.core.execute_with_state(1, &mut observer).0;
        #[cfg(test)]
        if let Some(exception) = observer.exception {
            self.record_exception_event(exception, origin);
        }
        let instruction_executed = match observer.exception {
            Some(Exception::Interrupt(..)) => false,
            Some(Exception::AddressError {
                address,
                address_space,
                ..
            }) if address == instruction_pc && matches!(address_space.fc(), 2 | 6) => false,
            _ => true,
        };
        if instruction_executed {
            #[cfg(test)]
            let instruction_opcode = instruction_opcode.unwrap_or(self.core.ir);
            let completed_instruction = Cps2MainCpuInstructionTrace {
                program_counter: instruction_pc,
                next_fetch_target: self.core.pc,
                #[cfg(test)]
                semantics: classify_instruction_semantics(instruction_opcode),
                #[cfg(test)]
                decrement_and_branch_counter_low_word: decrement_and_branch_counter_low_word(
                    instruction_opcode,
                    &self.core.dar,
                ),
            };
            self.last_instruction = Some(completed_instruction);
            #[cfg(test)]
            if observer.exception.is_none() {
                let captured_window_completed = self
                    .interrupt_delivery_ledger
                    .record_post_first_privilege_instruction(
                        Cps2ResearchPostPrivilegeInstruction {
                            trace: completed_instruction,
                            status_register: self.status_register(),
                        },
                    );
                if captured_window_completed {
                    self.core.mem.finish_research_post_privilege_read_capture();
                }
            }
        }

        #[cfg(test)]
        self.record_instruction_ipl_transition(
            origin,
            observer.exception.is_some(),
            rte_frame_before,
            instruction_opcode,
        );

        if let Some(Exception::AddressError {
            address,
            processing_state,
            ..
        }) = observer.exception
        {
            if processing_state != ProcessingState::Group0Exception
                && self.group_zero_origin.is_none()
            {
                self.group_zero_origin = Some(address);
            }
        } else if self.core.processing_state == ProcessingState::Normal {
            self.group_zero_origin = None;
        }

        if self.is_halted() {
            let detail = self
                .group_zero_origin
                .or(match observer.exception {
                    Some(Exception::AddressError { address, .. }) => Some(address),
                    _ => None,
                })
                .map(|address| {
                    format!(
                        "unaligned CPS-2 word access at {address:#010x}; r68k halted during Group-0 exception delivery"
                    )
                })
                .unwrap_or_else(|| "r68k CPS-2 main CPU entered a terminal halted state".to_owned());
            return Err(detail);
        }
        let cycles = u32::try_from(cycles)
            .map_err(|_| format!("r68k returned invalid CPS-2 cycle count {cycles}"))?;
        if cycles == 0 {
            return Err(format!(
                "r68k made no CPS-2 main-CPU cycle progress at {instruction_pc:#010x}"
            ));
        }
        Ok(Cps2MainCpuStep {
            cycles,
            instruction_executed,
        })
    }

    /// Requests an autovectored board interrupt and, when the current IPL
    /// permits it, performs only the interrupt-acknowledge boundary. Handler
    /// instructions remain part of the next scheduled CPU slice.
    pub(crate) fn deliver_autovector(&mut self, level: u8) -> Result<bool, String> {
        if !(1..=7).contains(&level) {
            return Err(format!("invalid CPS-2 interrupt level {level}"));
        }
        if self.is_halted() {
            return Err("cannot deliver a CPS-2 interrupt to a halted r68k core".to_owned());
        }

        #[cfg(test)]
        let origin = self.research_step_origin(self.core.pc);

        self.core.int_ctrl.request_interrupt(level);
        let interrupt_mask = ((self.core.int_mask >> 8) & 7) as u8;
        let accepted = if level == 7 {
            self.core.irq_level != 7
        } else {
            level > interrupt_mask
        };
        #[cfg(test)]
        self.interrupt_delivery_ledger
            .record_request(level, interrupt_mask, accepted);
        if !accepted {
            return Ok(false);
        }

        let mut observer = Cps2ExceptionObserver::default();
        self.core.execute_with_state(1, &mut observer);
        #[cfg(test)]
        if let Some(exception) = observer.exception {
            self.record_exception_event(exception, origin);
        }
        if self.is_halted() {
            return Err(format!(
                "r68k halted while delivering CPS-2 autovector IRQ{level}"
            ));
        }
        let acknowledged = match observer.exception {
            Some(Exception::Interrupt(accepted_level, _)) if accepted_level == level => Ok(true),
            other => Err(format!(
                "r68k did not acknowledge requested CPS-2 IRQ{level}: observed {other:?}"
            )),
        };
        #[cfg(test)]
        if acknowledged.is_ok() {
            self.interrupt_delivery_ledger.record_acknowledgement(level);
        }
        #[cfg(test)]
        self.record_interrupt_acknowledgement_ipl_transition(
            level,
            origin,
            observer.exception.is_some(),
        );
        acknowledged
    }

    pub(crate) const fn terminal_fault_program_counter(&self) -> Option<u32> {
        self.group_zero_origin
    }

    #[cfg(test)]
    pub(crate) const fn data_register(&self, index: usize) -> Option<u32> {
        if index < 8 {
            Some(self.core.dar[index])
        } else {
            None
        }
    }

    /// Captures the research facts that must be read before the core executes.
    #[cfg(test)]
    fn research_step_origin(&self, program_counter: u32) -> ResearchStepOrigin {
        ResearchStepOrigin {
            before_status_register: self.status_register(),
            program_counter,
            preceding_instruction: self.last_instruction,
            stack_pointer_before: self.core.dar[15],
        }
    }

    #[cfg(test)]
    fn record_instruction_ipl_transition(
        &mut self,
        origin: ResearchStepOrigin,
        exception_observed: bool,
        rte_frame_before: Option<Cps2ResearchExceptionFrameFacts>,
        instruction_opcode: Option<u16>,
    ) {
        let ResearchStepOrigin {
            before_status_register,
            program_counter,
            preceding_instruction,
            stack_pointer_before,
        } = origin;
        let after_status_register = self.status_register();
        let next_fetch_target = self.core.pc;
        if interrupt_priority_level(before_status_register)
            == interrupt_priority_level(after_status_register)
        {
            return;
        }
        self.interrupt_delivery_ledger
            .record_ipl_transition(Cps2ResearchIplTransition {
                source: classify_instruction_ipl_transition(
                    instruction_opcode.unwrap_or(self.core.ir),
                ),
                move_to_status_operand: move_to_status_operand(
                    instruction_opcode.unwrap_or(self.core.ir),
                ),
                interrupt_level: None,
                before_status_register,
                after_status_register,
                program_counter,
                next_fetch_target,
                preceding_instruction,
                exception_observed,
                rte_frame_before,
                stack_pointer_delta: wrapping_stack_pointer_delta(
                    self.core.dar[15],
                    stack_pointer_before,
                ),
            });
    }

    #[cfg(test)]
    fn record_interrupt_acknowledgement_ipl_transition(
        &mut self,
        level: u8,
        origin: ResearchStepOrigin,
        exception_observed: bool,
    ) {
        let ResearchStepOrigin {
            before_status_register,
            program_counter,
            preceding_instruction,
            stack_pointer_before,
        } = origin;
        let after_status_register = self.status_register();
        let next_fetch_target = self.core.pc;
        if interrupt_priority_level(before_status_register)
            == interrupt_priority_level(after_status_register)
        {
            return;
        }
        self.interrupt_delivery_ledger
            .record_ipl_transition(Cps2ResearchIplTransition {
                source: Cps2ResearchIplTransitionSource::InterruptAcknowledge,
                move_to_status_operand: None,
                interrupt_level: Some(level),
                before_status_register,
                after_status_register,
                program_counter,
                next_fetch_target,
                preceding_instruction,
                exception_observed,
                rte_frame_before: None,
                stack_pointer_delta: wrapping_stack_pointer_delta(
                    self.core.dar[15],
                    stack_pointer_before,
                ),
            });
    }

    #[cfg(test)]
    fn record_exception_event(&mut self, exception: Exception, origin: ResearchStepOrigin) {
        let ResearchStepOrigin {
            before_status_register,
            program_counter,
            preceding_instruction,
            stack_pointer_before,
        } = origin;
        let after_status_register = self.status_register();
        let next_fetch_target = self.core.pc;
        let started_post_privilege_capture = self.interrupt_delivery_ledger.record_exception_event(
            Cps2ResearchExceptionEvent {
                kind: classify_exception_kind(exception),
                interrupt_level: exception_interrupt_level(exception),
                before_status_register,
                after_status_register,
                program_counter,
                next_fetch_target,
                preceding_instruction,
                exception_frame: self.research_exception_frame_facts(),
                stack_pointer_delta: wrapping_stack_pointer_delta(
                    self.core.dar[15],
                    stack_pointer_before,
                ),
            },
            self.input_read_counts(),
        );
        if started_post_privilege_capture {
            self.core.mem.begin_research_post_privilege_read_capture();
        }
    }

    #[cfg(test)]
    fn research_exception_frame_facts(&self) -> Option<Cps2ResearchExceptionFrameFacts> {
        let stack_pointer = self.core.dar[15];
        Some(Cps2ResearchExceptionFrameFacts {
            saved_status_register: self.core.mem.read_data16(stack_pointer).ok()?,
            return_target: self
                .core
                .mem
                .read_data32(stack_pointer.wrapping_add(2))
                .ok()?,
        })
    }

    #[cfg(test)]
    fn input_read_counts(&self) -> [u64; 3] {
        let diagnostics = self.core.mem.access_diagnostics();
        [
            diagnostics.input0_read_count,
            diagnostics.input1_read_count,
            diagnostics.input2_read_count,
        ]
    }
}

#[cfg(test)]
fn interrupt_priority_level(status_register: u16) -> u8 {
    ((status_register >> 8) & 7) as u8
}

#[cfg(test)]
fn classify_instruction_ipl_transition(opcode: u16) -> Cps2ResearchIplTransitionSource {
    match opcode {
        RTE_OPCODE => Cps2ResearchIplTransitionSource::ReturnFromException,
        STOP_OPCODE => Cps2ResearchIplTransitionSource::Stop,
        ORI_TO_STATUS_REGISTER_OPCODE
        | ANDI_TO_STATUS_REGISTER_OPCODE
        | EORI_TO_STATUS_REGISTER_OPCODE => {
            Cps2ResearchIplTransitionSource::ImmediateStatusRegisterOperation
        }
        _ if opcode & MOVE_TO_STATUS_REGISTER_MASK == MOVE_TO_STATUS_REGISTER_OPCODE => {
            Cps2ResearchIplTransitionSource::MoveToStatusRegister
        }
        _ => Cps2ResearchIplTransitionSource::OtherInstruction,
    }
}

#[cfg(test)]
fn classify_instruction_semantics(opcode: u16) -> Cps2ResearchInstructionSemantics {
    match opcode {
        RTE_OPCODE => Cps2ResearchInstructionSemantics::ReturnFromException,
        0x4e75 | 0x4e77 => Cps2ResearchInstructionSemantics::ReturnFromSubroutine,
        STOP_OPCODE => Cps2ResearchInstructionSemantics::Stop,
        0x4e40..=0x4e4f => Cps2ResearchInstructionSemantics::Trap,
        _ if opcode & 0xff00 == 0x6100 => Cps2ResearchInstructionSemantics::BranchToSubroutine,
        _ if opcode & 0xf000 == 0x6000 => Cps2ResearchInstructionSemantics::Branch,
        _ if opcode & 0xf0f8 == 0x50c8 => Cps2ResearchInstructionSemantics::DecrementAndBranch,
        _ if opcode & 0xffc0 == 0x4e80 => Cps2ResearchInstructionSemantics::JumpToSubroutine,
        _ if opcode & 0xffc0 == 0x4ec0 => Cps2ResearchInstructionSemantics::Jump,
        _ if opcode & MOVE_TO_STATUS_REGISTER_MASK == MOVE_TO_STATUS_REGISTER_OPCODE => {
            Cps2ResearchInstructionSemantics::MoveToStatusRegister
        }
        _ => Cps2ResearchInstructionSemantics::Other,
    }
}

#[cfg(test)]
fn decrement_and_branch_counter_low_word(opcode: u16, data_registers: &[u32]) -> Option<u16> {
    (classify_instruction_semantics(opcode) == Cps2ResearchInstructionSemantics::DecrementAndBranch)
        .then(|| {
            data_registers
                .get(usize::from(opcode & 7))
                .copied()
                .map(|value| value as u16)
        })
        .flatten()
}

#[cfg(test)]
fn move_to_status_operand(opcode: u16) -> Option<Cps2ResearchMoveToStatusOperand> {
    if opcode & MOVE_TO_STATUS_REGISTER_MASK != MOVE_TO_STATUS_REGISTER_OPCODE {
        return None;
    }
    let mode = (opcode >> 3) & 7;
    let register = (opcode & 7) as u8;
    Some(match (mode, register) {
        (0, register) => Cps2ResearchMoveToStatusOperand::DataRegister(register),
        (2, register) => Cps2ResearchMoveToStatusOperand::AddressIndirect(register),
        (3, register) => Cps2ResearchMoveToStatusOperand::AddressPostIncrement(register),
        (4, register) => Cps2ResearchMoveToStatusOperand::AddressPreDecrement(register),
        (5, register) => Cps2ResearchMoveToStatusOperand::AddressDisplacement(register),
        (6, register) => Cps2ResearchMoveToStatusOperand::AddressIndex(register),
        (7, 0) => Cps2ResearchMoveToStatusOperand::AbsoluteWord,
        (7, 1) => Cps2ResearchMoveToStatusOperand::AbsoluteLong,
        (7, 2) => Cps2ResearchMoveToStatusOperand::ProgramCounterDisplacement,
        (7, 3) => Cps2ResearchMoveToStatusOperand::ProgramCounterIndex,
        (7, 4) => Cps2ResearchMoveToStatusOperand::Immediate,
        _ => Cps2ResearchMoveToStatusOperand::Invalid,
    })
}

#[cfg(test)]
fn classify_exception_kind(exception: Exception) -> Cps2ResearchExceptionKind {
    match exception {
        Exception::AddressError { .. } => Cps2ResearchExceptionKind::AddressError,
        Exception::IllegalInstruction(..) => Cps2ResearchExceptionKind::IllegalInstruction,
        Exception::Trap(..) => Cps2ResearchExceptionKind::Trap,
        Exception::PrivilegeViolation(..) => Cps2ResearchExceptionKind::PrivilegeViolation,
        Exception::UnimplementedInstruction(..) => {
            Cps2ResearchExceptionKind::UnimplementedInstruction
        }
        Exception::Interrupt(..) => Cps2ResearchExceptionKind::Interrupt,
    }
}

#[cfg(test)]
fn exception_interrupt_level(exception: Exception) -> Option<u8> {
    match exception {
        Exception::Interrupt(level, _) => Some(level),
        _ => None,
    }
}

#[cfg(test)]
fn wrapping_stack_pointer_delta(after: u32, before: u32) -> i32 {
    after.wrapping_sub(before) as i32
}

impl std::fmt::Debug for Cps2MainCpu {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Cps2MainCpu")
            .field("pc", &self.core.pc)
            .field("status_register", &self.status_register())
            .field("pending_irq_mask", &self.pending_irq_mask())
            .field("processing_state", &self.core.processing_state)
            .finish()
    }
}

impl Clone for Cps2MainCpu {
    fn clone(&self) -> Self {
        let mut core = ConfiguredCore::new_with(
            0,
            Cps2AutoInterruptController::default(),
            self.core.mem.clone(),
        );
        copy_core_registers(&mut core, &self.core);
        Self {
            core,
            last_instruction: self.last_instruction,
            group_zero_origin: self.group_zero_origin,
            #[cfg(test)]
            interrupt_delivery_ledger: self.interrupt_delivery_ledger.clone(),
        }
    }

    /// Copies into the existing core instead of building a new one, so rollback checkpoints keep
    /// the 64K-entry handler table `ConfiguredCore::new_with` generates. The copied fields are the
    /// ones `clone` carries onto a fresh core; the core's remaining private field is a per-
    /// instruction wait-state accumulator that `execute` zeroes before every instruction.
    fn clone_from(&mut self, source: &Self) {
        let Self {
            core,
            last_instruction,
            group_zero_origin,
            #[cfg(test)]
            interrupt_delivery_ledger,
        } = self;
        core.mem.clone_from(&source.core.mem);
        copy_core_registers(core, &source.core);
        *last_instruction = source.last_instruction;
        *group_zero_origin = source.group_zero_origin;
        #[cfg(test)]
        interrupt_delivery_ledger.clone_from(&source.interrupt_delivery_ledger);
    }
}

/// Every architectural field of `source` except the bus, which callers copy themselves.
fn copy_core_registers(
    core: &mut ConfiguredCore<Cps2AutoInterruptController, Cps2Bus>,
    source: &ConfiguredCore<Cps2AutoInterruptController, Cps2Bus>,
) {
    core.pc = source.pc;
    core.inactive_ssp = source.inactive_ssp;
    core.inactive_usp = source.inactive_usp;
    core.ir = source.ir;
    core.dar = source.dar;
    core.s_flag = source.s_flag;
    core.irq_level = source.irq_level;
    core.int_mask = source.int_mask;
    core.x_flag = source.x_flag;
    core.c_flag = source.c_flag;
    core.v_flag = source.v_flag;
    core.n_flag = source.n_flag;
    core.prefetch_addr = source.prefetch_addr;
    core.prefetch_data = source.prefetch_data;
    core.not_z_flag = source.not_z_flag;
    core.processing_state = source.processing_state;
    core.set_cycle_granularity(source.cycle_granularity());
    core.int_ctrl
        .restore_pending_mask(source.int_ctrl.pending_mask());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post_privilege_instruction(
        program_counter: u32,
        next_fetch_target: u32,
        semantics: Cps2ResearchInstructionSemantics,
    ) -> Cps2ResearchPostPrivilegeInstruction {
        Cps2ResearchPostPrivilegeInstruction {
            trace: Cps2MainCpuInstructionTrace {
                program_counter,
                next_fetch_target,
                semantics,
                decrement_and_branch_counter_low_word: None,
            },
            status_register: 0,
        }
    }

    #[test]
    fn dbcc_counter_fact_uses_only_the_selected_post_decrement_low_word() {
        let registers = [0x1234_5678, 0xabcd_ffff];

        assert_eq!(
            decrement_and_branch_counter_low_word(0x51c9, &registers),
            Some(0xffff)
        );
        assert_eq!(
            decrement_and_branch_counter_low_word(0x4e71, &registers),
            None
        );
        assert_eq!(
            decrement_and_branch_counter_low_word(0x51cf, &registers),
            None,
            "an unavailable data-register index must remain unreported"
        );
    }

    #[test]
    fn dbcc_termination_window_starts_only_when_the_loop_falls_through() {
        let mut ledger = Cps2ResearchInterruptDeliveryLedger {
            capture_post_first_privilege_instructions: true,
            ..Cps2ResearchInterruptDeliveryLedger::default()
        };
        let still_branching = post_privilege_instruction(
            0x100,
            0x0fe,
            Cps2ResearchInstructionSemantics::DecrementAndBranch,
        );
        let termination = post_privilege_instruction(
            0x100,
            0x104,
            Cps2ResearchInstructionSemantics::DecrementAndBranch,
        );
        let successor =
            post_privilege_instruction(0x104, 0x106, Cps2ResearchInstructionSemantics::Other);

        assert!(!ledger.record_post_first_privilege_instruction(still_branching));
        assert_eq!(ledger.first_post_privilege_dbcc_termination(), None);
        assert!(!ledger.record_post_first_privilege_instruction(termination));
        assert_eq!(
            ledger.first_post_privilege_dbcc_termination(),
            Some(termination)
        );
        assert_eq!(
            ledger.post_first_privilege_dbcc_terminations(),
            &[termination]
        );
        assert!(!ledger.record_post_first_privilege_instruction(successor));
        assert_eq!(
            ledger.post_first_privilege_dbcc_termination_instructions(),
            &[termination, successor]
        );
    }
}
