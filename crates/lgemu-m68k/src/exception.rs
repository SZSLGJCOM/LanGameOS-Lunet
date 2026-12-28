use crate::{
    Cpu68000Lite, M68kBus, M68kBusAccess, M68kBusAccessDirection, M68kBusAccessKind, M68kBusFault,
    M68kDoubleFault, M68kDoubleFaultStage, M68kStepError, M68kTerminalFault, M68kTerminalFaultKind,
    M68kTransferSize,
};

impl Cpu68000Lite {
    /// 68000 RESET: SSP from $0, PC from $4 (supervisor).
    ///
    /// A successful hardware reset is the only route that releases a sticky
    /// Group-0-delivery or first-fetch terminal state. Both reset vectors are
    /// read and the reset PC is validated before any prior terminal state or
    /// board HALT signal is cleared.
    pub fn apply_reset_vectors<M: M68kBus>(&mut self, memory: &mut M) -> Result<(), String> {
        let ssp = match memory.read_reset_supervisor32(0) {
            Ok(value) => value,
            Err(detail) => {
                self.record_reset_terminal_failure(
                    memory,
                    M68kTerminalFaultKind::ResetVector,
                    M68kBusFault::access_failure(
                        M68kBusAccess::new(
                            M68kBusAccessKind::ResetVector,
                            M68kBusAccessDirection::Read,
                            M68kTransferSize::Long,
                            0,
                            true,
                        ),
                        detail.clone(),
                    ),
                    format!("reset supervisor-stack vector read failed: {detail}"),
                );
                return Err(detail);
            }
        };
        let pc = match memory.read_reset_supervisor32(4) {
            Ok(value) => value,
            Err(detail) => {
                self.record_reset_terminal_failure(
                    memory,
                    M68kTerminalFaultKind::ResetVector,
                    M68kBusFault::access_failure(
                        M68kBusAccess::new(
                            M68kBusAccessKind::ResetVector,
                            M68kBusAccessDirection::Read,
                            M68kTransferSize::Long,
                            4,
                            true,
                        ),
                        detail.clone(),
                    ),
                    format!("reset program-counter vector read failed: {detail}"),
                );
                return Err(detail);
            }
        };
        if pc & 1 != 0 {
            let access = M68kBusAccess::new(
                M68kBusAccessKind::InstructionFetch,
                M68kBusAccessDirection::Read,
                M68kTransferSize::Word,
                pc,
                true,
            );
            let detail = memory.address_error_detail(access);
            self.record_reset_terminal_failure(
                memory,
                M68kTerminalFaultKind::ResetProgramCounter,
                M68kBusFault::address_error_with_detail(access, detail.clone()),
                format!("reset loaded an unaligned program counter: {detail}"),
            );
            return Err(detail);
        }

        self.a[7] = ssp;
        self.usp = 0;
        self.ssp = ssp;
        self.ssp_established = true;
        self.sr = 0x2700;
        self.pc = pc;
        self.clear_instruction_diagnostics();
        self.instruction_register = 0;
        self.last_bus_fault = None;
        self.last_fault_instruction_pc = None;
        self.exception_delivery_failed = false;
        self.group_zero_delivery_active = false;
        self.group_zero_delivery_failure = None;
        self.initial_instruction_fetch_pending = true;
        self.group_zero_handler_first_fetch_pending = false;
        self.terminal_fetch_failure = None;
        memory.set_halt_requested(false);
        Ok(())
    }

    fn record_reset_terminal_failure<M: M68kBus>(
        &mut self,
        memory: &mut M,
        kind: M68kTerminalFaultKind,
        fault: M68kBusFault,
        detail: String,
    ) {
        self.last_bus_fault = Some(fault.clone());
        self.last_fault_instruction_pc = Some(self.pc);
        if self.group_zero_delivery_failure.is_none() && self.terminal_fetch_failure.is_none() {
            self.terminal_fetch_failure = Some(M68kTerminalFault {
                kind,
                fault,
                detail,
            });
        }
        memory.set_halt_requested(true);
    }

    /// Autovector IRQ/NMI: level 1..=7 (7 = NMI). Vector number = 24 + level.
    pub fn apply_autovector<M: M68kBus>(
        &mut self,
        memory: &mut M,
        level: u8,
    ) -> Result<(), String> {
        self.ensure_group_zero_delivery_available()?;
        let level = level.clamp(1, 7);
        memory.raise_irq_pending(level);
        self.take_exception(memory, 24 + u32::from(level), Some(level))
    }

    /// Attempt an autovector while respecting the current IPL mask.
    pub fn try_autovector<M: M68kBus>(
        &mut self,
        memory: &mut M,
        level: u8,
    ) -> Result<bool, String> {
        self.ensure_group_zero_delivery_available()?;
        let level = level.clamp(1, 7);
        memory.raise_irq_pending(level);
        let ipl = ((self.sr >> 8) & 7) as u8;
        if level < 7 && level <= ipl {
            return Ok(false);
        }
        self.take_exception(memory, 24 + u32::from(level), Some(level))?;
        Ok(true)
    }

    /// Wake STOP when an interrupt is accepted.
    pub fn wake_stop_with_irq<M: M68kBus>(
        &mut self,
        memory: &mut M,
        level: u8,
    ) -> Result<bool, String> {
        self.ensure_group_zero_delivery_available()?;
        if !memory.halt_requested() {
            return self.try_autovector(memory, level);
        }
        let taken = self.try_autovector(memory, level)?;
        if taken {
            memory.set_halt_requested(false);
        }
        Ok(taken)
    }

    pub(crate) fn take_exception<M: M68kBus>(
        &mut self,
        memory: &mut M,
        vector: u32,
        ipl: Option<u8>,
    ) -> Result<(), String> {
        self.take_exception_at(memory, vector, ipl, self.pc)
    }

    /// Saves `saved_pc` in a standard MC68000 six-byte exception frame and
    /// transfers to the handler named by the exception-vector data view.
    pub(crate) fn take_exception_at<M: M68kBus>(
        &mut self,
        memory: &mut M,
        vector: u32,
        ipl: Option<u8>,
        saved_pc: u32,
    ) -> Result<(), String> {
        let result = (|| {
            let sr = self.sr;
            // The 68000 saves the pre-exception state, enters supervisor mode, and
            // disables tracing before execution begins at the vector target.
            let mut next_sr = (sr | Self::SUPERVISOR_BIT) & !Self::TRACE_BIT;
            if let Some(level) = ipl {
                next_sr = (next_sr & !0x0700) | (u16::from(level & 7) << 8);
            }
            // A normal exception's vector and stack accesses occur in
            // supervisor context even when the faulting instruction started
            // in user mode. The per-step bus adapter uses this hook solely to
            // retain the correct FC in a structured fault record.
            memory.set_m68k_supervisor_context(true);
            let handler = memory.read_exception_vector32(vector.saturating_mul(4))?;

            // Public serialized CPU state may restore SR directly. When that
            // produces a user-mode CPU before an SSP has ever been established,
            // preserve the caller-provided active stack as the initial supervisor
            // stack instead of wrapping a zero SSP on the first exception.
            if !self.is_supervisor() && !self.ssp_established && self.ssp == 0 {
                self.ssp = self.a[7];
            }
            self.set_status_register(next_sr);
            let sp = self.a[7].wrapping_sub(6);
            memory.write16(sp, sr)?;
            memory.write32(sp.wrapping_add(2), saved_pc)?;
            self.a[7] = sp;
            // Preserve the vector target exactly. An all-zero vector has no
            // executable handler in this bounded core, so retain the completed
            // exception frame and request a board halt rather than executing the
            // reset-vector bytes as an instruction stream.
            self.pc = handler;
            if handler == 0 {
                memory.set_halt_requested(true);
            }
            // Six internal cycles, the 6-byte frame, the vector read, and the
            // second prefetch at the handler (MC68000 34-cycle trap timing).
            self.idle(6 + 12 + 8 + 4);
            Ok(())
        })();

        // Regular exception delivery intentionally remains an explicit normal
        // error boundary. In particular, a stack or vector access failure must
        // not be reinterpreted as a recursive Group-0 exception by `step`.
        if result.is_err() {
            self.exception_delivery_failed = true;
        }
        result
    }

    /// Delivers a MC68000 Group-0 address error through vector 3.
    ///
    /// The frame follows the original 68000 fourteen-byte layout documented
    /// in the Motorola/NXP 68000 Family Programmer's Reference Manual,
    /// appendix B: special status word, fault address, instruction register,
    /// old status register, and saved program counter. Frame writes happen
    /// before the vector read. Any stack or vector failure is terminal: the
    /// bounded core cannot safely recurse into another Group-0 frame.
    ///
    /// Saved-PC policy is intentionally limited to this self-authored subset:
    /// an initial instruction-fetch fault saves its faulting fetch address;
    /// an instruction-extension or data fault saves the step's starting PC.
    /// It does not model the original processor's prefetch-internal recovery
    /// state and must not be treated as prefetch-exact compatibility evidence.
    pub(crate) fn take_group_zero_address_error<M: M68kBus>(
        &mut self,
        memory: &mut M,
        original_fault: M68kBusFault,
        instruction_pc: u32,
        instruction_register: u16,
    ) -> Result<(), M68kStepError> {
        if self.group_zero_delivery_active {
            memory.set_halt_requested(true);
            let failure = M68kDoubleFault {
                original_fault,
                stage: M68kDoubleFaultStage::GroupZeroStack,
                detail: "nested Group-0 delivery was requested".to_owned(),
            };
            self.group_zero_delivery_failure = Some(failure.clone());
            return Err(M68kStepError::DoubleFault(failure));
        }

        self.group_zero_delivery_active = true;
        let result = (|| {
            let old_sr = self.sr;
            let next_sr = (old_sr | Self::SUPERVISOR_BIT) & !Self::TRACE_BIT;

            // A user-mode restoration can carry an unset inactive SSP. Keep
            // the existing standard-exception fallback so the first address
            // error still stacks on a concrete supervisor bank.
            if !self.is_supervisor() && !self.ssp_established && self.ssp == 0 {
                self.ssp = self.a[7];
            }
            self.set_status_register(next_sr);

            let frame_sp = self.a[7].wrapping_sub(14);
            if frame_sp & 1 != 0 {
                return Err((
                    M68kDoubleFaultStage::GroupZeroStack,
                    format!("unaligned Group-0 supervisor stack frame at {frame_sp:#010x}"),
                ));
            }
            self.a[7] = frame_sp;
            memory
                .write16(
                    frame_sp,
                    original_fault.access.group_zero_special_status_word(),
                )
                .map_err(|detail| (M68kDoubleFaultStage::GroupZeroStack, detail))?;
            memory
                .write32(frame_sp.wrapping_add(2), original_fault.access.address)
                .map_err(|detail| (M68kDoubleFaultStage::GroupZeroStack, detail))?;
            memory
                .write16(frame_sp.wrapping_add(6), instruction_register)
                .map_err(|detail| (M68kDoubleFaultStage::GroupZeroStack, detail))?;
            memory
                .write16(frame_sp.wrapping_add(8), old_sr)
                .map_err(|detail| (M68kDoubleFaultStage::GroupZeroStack, detail))?;
            let saved_pc = if original_fault.access.kind == M68kBusAccessKind::InstructionFetch {
                original_fault.access.address
            } else {
                instruction_pc
            };
            memory
                .write32(frame_sp.wrapping_add(10), saved_pc)
                .map_err(|detail| (M68kDoubleFaultStage::GroupZeroStack, detail))?;

            // Vector reads occur only after the complete Group-0 frame is in
            // place, and use the ordinary exception-vector data view.
            let handler = memory
                .read_exception_vector32(3 * 4)
                .map_err(|detail| (M68kDoubleFaultStage::GroupZeroVector, detail))?;
            self.pc = handler;
            // The first handler fetch remains part of exception processing.
            // It is handled as a sticky terminal boundary if it faults, rather
            // than being reinterpreted as a new Group-0 exception on the next
            // call to `step_with_group_zero_delivery`.
            self.group_zero_handler_first_fetch_pending = true;
            Ok(())
        })();
        self.group_zero_delivery_active = false;

        result.map_err(|(stage, detail)| {
            memory.set_halt_requested(true);
            let failure = M68kDoubleFault {
                original_fault,
                stage,
                detail,
            };
            self.group_zero_delivery_failure = Some(failure.clone());
            M68kStepError::DoubleFault(failure)
        })
    }

    /// Delivers vector 8 after a supervisor-only instruction was decoded in
    /// user mode. The 68000 stacks the address of that instruction, not the
    /// next instruction or an extension word.
    pub(crate) fn take_privilege_violation<M: M68kBus>(
        &mut self,
        memory: &mut M,
        instruction_pc: u32,
    ) -> Result<(), String> {
        self.take_exception_at(memory, 8, None, instruction_pc)
    }

    /// Returns whether a supervisor-only instruction may proceed. On a user
    /// attempt this takes vector 8 and leaves the caller to report the
    /// instruction as consumed.
    pub(crate) fn require_supervisor<M: M68kBus>(
        &mut self,
        memory: &mut M,
        instruction_pc: u32,
    ) -> Result<bool, String> {
        if self.is_supervisor() {
            return Ok(true);
        }
        self.take_privilege_violation(memory, instruction_pc)?;
        Ok(false)
    }
}
