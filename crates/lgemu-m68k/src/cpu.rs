use crate::{
    M68kBus, M68kBusFault, M68kBusFaultKind, M68kStepError, M68kTerminalFault,
    M68kTerminalFaultKind, bus_adapter::FaultCapturingBus,
};
use serde::{Deserialize, Serialize};

/// The most recently fetched opcode retained for bounded fault diagnostics.
///
/// It is diagnostic context, not architectural machine state. A failed
/// instruction fetch leaves this value unchanged, which lets a caller relate
/// an alignment fault to the preceding completed control transfer without
/// changing the CPU's address-error behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M68kInstructionTrace {
    pub program_counter: u32,
    pub opcode: u16,
}

/// The effective address of a successfully completed PC-relative MOVEA.L
/// brief-indexed data load.
///
/// This is bounded diagnostic context rather than architectural machine
/// state. Board integrations may project the address into board-specific
/// non-sensitive facts, but must not use it to choose a different bus view or
/// retry execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M68kPcRelativeLongMoveaTrace {
    pub instruction_program_counter: u32,
    pub destination_address_register: u8,
    pub effective_address: u32,
    pub next_instruction_sequence: u64,
}

/// MC68000 core: full instruction set, exceptions, and bus-cycle counts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cpu68000Lite {
    pub d: [u32; 8],
    pub a: [u32; 8],
    pub pc: u32,
    pub sr: u16,
    /// Inactive user stack pointer when the CPU is in supervisor state.
    /// `a[7]` always remains the currently active stack pointer.
    #[serde(default)]
    pub(crate) usp: u32,
    /// Inactive supervisor stack pointer when the CPU is in user state.
    /// `a[7]` always remains the currently active stack pointer.
    #[serde(default)]
    pub(crate) ssp: u32,
    /// Set once reset (or an explicit write) has loaded the SSP, so a
    /// legitimate SSP of 0 is not mistaken for "never set". Older snapshots
    /// deserialize it as false and keep the previous `ssp == 0` fallback.
    #[serde(default)]
    pub(crate) ssp_established: bool,
    #[serde(skip)]
    last_instruction: Option<M68kInstructionTrace>,
    #[serde(skip)]
    last_instruction_sequence: u64,
    #[serde(skip)]
    last_pc_relative_long_movea: Option<M68kPcRelativeLongMoveaTrace>,
    /// Architectural instruction register retained across an instruction
    /// fetch. Unlike `last_instruction` this is used only when constructing a
    /// Group-0 frame for the currently executing instruction or its next
    /// instruction fetch.
    #[serde(default)]
    pub(crate) instruction_register: u16,
    #[serde(skip)]
    pub(crate) last_bus_fault: Option<M68kBusFault>,
    #[serde(skip)]
    pub(crate) last_fault_instruction_pc: Option<u32>,
    #[serde(skip)]
    pub(crate) exception_delivery_failed: bool,
    #[serde(skip)]
    pub(crate) group_zero_delivery_active: bool,
    #[serde(default)]
    pub(crate) group_zero_delivery_failure: Option<crate::M68kDoubleFault>,
    #[serde(default)]
    pub(crate) initial_instruction_fetch_pending: bool,
    #[serde(default)]
    pub(crate) group_zero_handler_first_fetch_pending: bool,
    #[serde(default)]
    pub(crate) terminal_fetch_failure: Option<M68kTerminalFault>,
    /// Bus and internal cycles consumed by the step in progress.
    #[serde(skip)]
    pub(crate) step_cycles: u32,
}

impl Cpu68000Lite {
    pub fn new(entry_point: u32) -> Self {
        Self {
            d: [0; 8],
            a: [0; 8],
            pc: entry_point,
            sr: 0x2700,
            usp: 0,
            ssp: 0,
            ssp_established: false,
            last_instruction: None,
            last_instruction_sequence: 0,
            last_pc_relative_long_movea: None,
            instruction_register: 0,
            last_bus_fault: None,
            last_fault_instruction_pc: None,
            exception_delivery_failed: false,
            group_zero_delivery_active: false,
            group_zero_delivery_failure: None,
            initial_instruction_fetch_pending: false,
            group_zero_handler_first_fetch_pending: false,
            terminal_fetch_failure: None,
            step_cycles: 0,
        }
    }

    /// Returns whether the supervisor stack is active.
    #[inline]
    pub const fn is_supervisor(&self) -> bool {
        self.sr & Self::SUPERVISOR_BIT != 0
    }

    /// Returns the saved or active user stack pointer without changing mode.
    pub const fn user_stack_pointer(&self) -> u32 {
        if self.is_supervisor() {
            self.usp
        } else {
            self.a[7]
        }
    }

    /// Returns the saved or active supervisor stack pointer without changing mode.
    pub const fn supervisor_stack_pointer(&self) -> u32 {
        if self.is_supervisor() {
            self.a[7]
        } else {
            self.ssp
        }
    }

    /// Updates the user stack pointer without changing the current execution mode.
    pub fn set_user_stack_pointer(&mut self, value: u32) {
        if self.is_supervisor() {
            self.usp = value;
        } else {
            self.a[7] = value;
        }
    }

    /// Updates the supervisor stack pointer without changing the current execution mode.
    pub fn set_supervisor_stack_pointer(&mut self, value: u32) {
        if self.is_supervisor() {
            self.a[7] = value;
        } else {
            self.ssp = value;
        }
        self.ssp_established = true;
    }

    /// Replaces SR and swaps A7 between USP and SSP when the S bit changes.
    ///
    /// Direct writes to the public `sr` field are retained for serialized
    /// compatibility, but CPU instructions and board integrations that alter
    /// the complete status register must use this method to preserve stack
    /// bank ownership.
    /// Unimplemented SR bits always read as zero.
    pub fn set_status_register(&mut self, value: u16) {
        let value = value & crate::flags::STATUS_REGISTER_MASK;
        let was_supervisor = self.is_supervisor();
        let will_be_supervisor = value & Self::SUPERVISOR_BIT != 0;
        if was_supervisor != will_be_supervisor {
            if was_supervisor {
                self.ssp = self.a[7];
                self.a[7] = self.usp;
            } else {
                self.usp = self.a[7];
                self.a[7] = self.ssp;
            }
        }
        self.sr = value;
    }

    pub(crate) const SUPERVISOR_BIT: u16 = 0x2000;
    pub(crate) const TRACE_BIT: u16 = 0x8000;

    /// Returns the most recently fetched opcode, if the CPU has completed a
    /// fetch since construction or state restore.
    ///
    /// This supports bounded diagnostics only; it neither changes execution
    /// nor turns a failed address error into a successful transfer.
    pub const fn last_instruction(&self) -> Option<M68kInstructionTrace> {
        self.last_instruction
    }

    /// Returns the sequence number of the most recently fetched opcode.
    ///
    /// This monotonically wrapping diagnostic counter is intentionally not
    /// architectural state and is reset with the processor.
    pub const fn last_instruction_sequence(&self) -> u64 {
        self.last_instruction_sequence
    }

    /// Returns the latest completed PC-relative MOVEA.L data-load trace.
    ///
    /// Consumers must additionally establish a direct control-flow
    /// relationship before treating this as provenance for a later
    /// instruction.
    pub const fn last_pc_relative_long_movea_trace(&self) -> Option<M68kPcRelativeLongMoveaTrace> {
        self.last_pc_relative_long_movea
    }

    pub(crate) fn clear_instruction_diagnostics(&mut self) {
        self.last_instruction = None;
        self.last_instruction_sequence = 0;
        self.last_pc_relative_long_movea = None;
    }

    pub(crate) fn record_pc_relative_long_movea(
        &mut self,
        destination_address_register: usize,
        effective_address: u32,
    ) {
        if let Some(instruction) = self.last_instruction {
            self.last_pc_relative_long_movea = Some(M68kPcRelativeLongMoveaTrace {
                instruction_program_counter: instruction.program_counter,
                destination_address_register: destination_address_register as u8,
                effective_address,
                next_instruction_sequence: self.last_instruction_sequence.wrapping_add(1),
            });
        }
    }

    /// Returns the first structured bus fault captured by the most recent
    /// step. A successfully delivered address error remains visible here even
    /// though execution has transferred to vector 3.
    pub fn last_bus_fault(&self) -> Option<&M68kBusFault> {
        self.last_bus_fault.as_ref()
    }

    /// Returns the sticky terminal failure from Group-0 delivery, if any.
    ///
    /// It is intentionally independent from the board STOP signal: an IRQ
    /// must not revive a CPU after its exception stack or vector path failed.
    pub fn group_zero_delivery_failure(&self) -> Option<&crate::M68kDoubleFault> {
        self.group_zero_delivery_failure.as_ref()
    }

    /// Returns a sticky terminal first-fetch failure, if one occurred before
    /// normal instruction execution could begin.
    pub fn terminal_fetch_failure(&self) -> Option<&M68kTerminalFault> {
        self.terminal_fetch_failure.as_ref()
    }

    fn terminal_step_error(&self) -> Option<M68kStepError> {
        self.group_zero_delivery_failure
            .as_ref()
            .cloned()
            .map(M68kStepError::DoubleFault)
            .or_else(|| {
                self.terminal_fetch_failure
                    .as_ref()
                    .cloned()
                    .map(M68kStepError::TerminalFault)
            })
    }

    pub(crate) fn ensure_group_zero_delivery_available(&self) -> Result<(), String> {
        match self.terminal_step_error() {
            Some(error) => Err(format!("MC68000 is terminal: {error}")),
            None => Ok(()),
        }
    }

    /// Compatibility step surface for existing board integrations.
    ///
    /// This retains the terminal-error behavior of the prior bounded core:
    /// it records but does not automatically deliver a Group-0 exception.
    /// Integrations that have a reviewed Group-0 lifecycle must opt into
    /// `Self::step_with_group_zero_delivery`.
    ///
    /// New integrations that need the fault class and access context should
    /// use `Self::step_with_faults`.
    pub fn step<M: M68kBus>(&mut self, memory: &mut M) -> Result<u8, String> {
        self.step_with_faults(memory).map_err(|error| match error {
            M68kStepError::BusFault(fault) => fault.detail,
            error => error.to_string(),
        })
    }

    /// Executes one instruction with structured bus-fault reporting.
    ///
    /// Word and long transactions are validated before they reach the board
    /// bus. Both an architectural address error and an ordinary backend
    /// access failure remain explicit errors. A reviewed board can then opt
    /// into `Self::step_with_group_zero_delivery`; callers such as the CPS-2
    /// research probe intentionally retain a terminal boundary.
    pub fn step_with_faults<M: M68kBus>(&mut self, memory: &mut M) -> Result<u8, M68kStepError> {
        // Checked per instruction: test the sticky failures before building an error.
        if (self.group_zero_delivery_failure.is_some() || self.terminal_fetch_failure.is_some())
            && let Some(error) = self.terminal_step_error()
        {
            return Err(error);
        }
        let program_counter = self.pc;
        self.step_cycles = 0;
        self.last_bus_fault = None;
        self.last_fault_instruction_pc = None;
        self.exception_delivery_failed = false;
        let first_fetch_terminal_kind = if self.group_zero_handler_first_fetch_pending {
            Some(M68kTerminalFaultKind::GroupZeroHandlerFirstFetch)
        } else if self.initial_instruction_fetch_pending {
            Some(M68kTerminalFaultKind::ResetFirstInstructionFetch)
        } else {
            None
        };

        let (execution_result, fault, initial_fetch_succeeded) = {
            let mut bus = FaultCapturingBus::new(memory, self.is_supervisor());
            let (execution_result, initial_fetch_succeeded) = match bus
                .read_initial_instruction16(program_counter)
            {
                Ok(opcode) => {
                    self.instruction_register = opcode;
                    self.last_instruction_sequence = self.last_instruction_sequence.wrapping_add(1);
                    self.last_instruction = Some(M68kInstructionTrace {
                        program_counter,
                        opcode,
                    });
                    self.pc = self.pc.wrapping_add(2);
                    self.step_cycles = 4;
                    (self.execute(opcode, &mut bus), true)
                }
                Err(error) => (Err(error), false),
            };
            (execution_result, bus.take_fault(), initial_fetch_succeeded)
        };

        if initial_fetch_succeeded {
            self.initial_instruction_fetch_pending = false;
            self.group_zero_handler_first_fetch_pending = false;
        }

        match execution_result {
            Ok(()) => Ok(u8::try_from(self.step_cycles).unwrap_or(u8::MAX)),
            Err(error) => {
                let Some(fault) = fault else {
                    return Err(M68kStepError::Execution(error));
                };
                self.last_bus_fault = Some(fault.clone());
                self.last_fault_instruction_pc = Some(program_counter);
                // Reset and Group-0 handler boundaries cover the opcode
                // fetch itself only. Once that fetch completed, extension and
                // operand accesses resume ordinary fault semantics.
                if !initial_fetch_succeeded && let Some(kind) = first_fetch_terminal_kind {
                    self.initial_instruction_fetch_pending = false;
                    self.group_zero_handler_first_fetch_pending = false;
                    memory.set_halt_requested(true);
                    let terminal = M68kTerminalFault {
                        kind,
                        detail: format!("first instruction fetch failed: {}", fault.detail),
                        fault,
                    };
                    self.terminal_fetch_failure = Some(terminal.clone());
                    return Err(M68kStepError::TerminalFault(terminal));
                }
                Err(M68kStepError::BusFault(fault))
            }
        }
    }

    /// Executes one instruction and explicitly delivers an architectural
    /// address error through MC68000 Group-0 vector 3.
    ///
    /// This is deliberately separate from `step` and `step_with_faults` so an
    /// unreviewed board probe cannot accidentally continue past a fault by
    /// interpreting arbitrary media as an exception handler.
    pub fn step_with_group_zero_delivery<M: M68kBus>(
        &mut self,
        memory: &mut M,
    ) -> Result<u8, M68kStepError> {
        match self.step_with_faults(memory) {
            Err(M68kStepError::BusFault(fault))
                if fault.kind == M68kBusFaultKind::AddressError
                    && !self.exception_delivery_failed =>
            {
                let Some(instruction_pc) = self.last_fault_instruction_pc else {
                    return Err(M68kStepError::Execution(
                        "captured address fault is missing its step program counter".to_owned(),
                    ));
                };
                self.take_group_zero_address_error(
                    memory,
                    fault,
                    instruction_pc,
                    self.instruction_register,
                )?;
                // Clocks spent before the faulting access plus the 50-clock
                // MC68000 address-error exception sequence.
                self.idle(50);
                Ok(u8::try_from(self.step_cycles).unwrap_or(u8::MAX))
            }
            result => result,
        }
    }
}
