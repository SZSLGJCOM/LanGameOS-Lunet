mod state;

use crate::{
    Sh2AccessWidth, Sh2Bus, Sh2Error, Sh2InterruptRequestError, Sh2ProgramCounterError,
    Sh2RegisterError,
};

const SR_T: u32 = 1 << 0;
const SR_S: u32 = 1 << 1;
const SR_Q: u32 = 1 << 8;
const SR_M: u32 = 1 << 9;
const SR_WRITABLE_MASK: u32 = 0x0000_03f3;
const SR_RESET_VALUE: u32 = 0x0000_00f0;
const SR_INTERRUPT_MASK: u32 = 0x0000_00f0;
const SR_INTERRUPT_MASK_SHIFT: u32 = 4;
const SH2_INTERRUPT_ENTRY_MINIMUM_CORE_CYCLES: u8 = 8;
const SH2_TRAPA_MINIMUM_CORE_CYCLES: u8 = 8;
const SH2_EXTERNAL_AUTOVECTOR_BASE: u8 = 64;
const SH2_MAC_48_MINIMUM: i64 = -(1_i64 << 47);
const SH2_MAC_48_MAXIMUM: i64 = (1_i64 << 47) - 1;

/// One externally resolved, maskable SH-2 interrupt request.
///
/// The CPU intentionally accepts a priority and vector rather than a board pin number. A board
/// interrupt controller owns source latching, vector mode, and acknowledgement semantics; this
/// foundation only applies SH-2 priority masking and exception entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sh2MaskableInterrupt {
    priority: u8,
    vector: u8,
}

impl Sh2MaskableInterrupt {
    /// Creates one already-arbitrated maskable interrupt request.
    pub const fn new(priority: u8, vector: u8) -> Result<Self, Sh2InterruptRequestError> {
        if priority == 0 || priority > 15 {
            return Err(Sh2InterruptRequestError::InvalidPriority { priority });
        }
        Ok(Self { priority, vector })
    }

    /// Creates the SH-2 autovector request for an asserted external priority line.
    ///
    /// This is only suitable for a board that has selected autovector mode. Boards with an
    /// interrupt controller must use [`Self::new`] with that controller's resolved vector.
    pub const fn autovector(priority: u8) -> Result<Self, Sh2InterruptRequestError> {
        match Self::new(priority, SH2_EXTERNAL_AUTOVECTOR_BASE + priority / 2) {
            Ok(request) => Ok(request),
            Err(error) => Err(error),
        }
    }

    pub const fn priority(self) -> u8 {
        self.priority
    }

    pub const fn vector(self) -> u8 {
        self.vector
    }
}

/// One successfully accepted maskable-interrupt entry.
///
/// `minimum_core_cycles` counts only the SH-2's documented core portion of exception entry. It
/// deliberately excludes vector, stack, instruction-fetch, and board bus wait states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sh2InterruptDelivery {
    priority: u8,
    vector: u8,
    return_pc: u32,
    handler_pc: u32,
    stack_pointer_before: u32,
    stack_pointer_after: u32,
    saved_status_register: u32,
    minimum_core_cycles: u8,
}

impl Sh2InterruptDelivery {
    pub const fn priority(self) -> u8 {
        self.priority
    }

    pub const fn vector(self) -> u8 {
        self.vector
    }

    pub const fn return_pc(self) -> u32 {
        self.return_pc
    }

    pub const fn handler_pc(self) -> u32 {
        self.handler_pc
    }

    pub const fn stack_pointer_before(self) -> u32 {
        self.stack_pointer_before
    }

    pub const fn stack_pointer_after(self) -> u32 {
        self.stack_pointer_after
    }

    pub const fn saved_status_register(self) -> u32 {
        self.saved_status_register
    }

    pub const fn minimum_core_cycles(self) -> u8 {
        self.minimum_core_cycles
    }
}

/// Byte order used for instruction fetches and multi-byte data accesses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[derive(langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub enum Sh2Endianness {
    #[default]
    Big,
    Little,
}

/// Treatment of unaligned data word and longword accesses.
///
/// The base SH-2 architecture uses [`Self::Strict`]. A board may opt into
/// [`Self::BytewiseFallback`] only when it models a documented compatible derivative: the CPU
/// first gives the bus a chance to service the original wide transaction, then performs ordered
/// byte transactions when the bus declines it. Instruction fetches always remain strictly aligned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[derive(langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub enum Sh2DataAlignmentPolicy {
    /// Reject unaligned data word and longword accesses with `AddressMisaligned`.
    #[default]
    Strict,
    /// Let the board service an unaligned data transaction, or fall back to ordered byte accesses.
    BytewiseFallback,
}

/// Result of one successfully retired 16-bit instruction.
///
/// `core_cycles` is the documented minimum core count for the decoded instruction. It excludes
/// wait states and contention outside the CPU core, so it is not a board elapsed-time measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sh2Step {
    pub pc: u32,
    pub opcode: u16,
    pub was_delay_slot: bool,
    pub next_pc: u32,
    pub branch_target: Option<u32>,
    pub core_cycles: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlowControl {
    Sequential,
    /// Retire the current instruction without advancing the architectural fetch address.
    ///
    /// The SH-2 SLEEP instruction uses this while it waits for an accepted exception. It is
    /// deliberately distinct from a branch: there is no delay-slot target to expose.
    Hold,
    ImmediateBranch(u32),
    DelayedBranch(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DataWidth {
    Byte,
    Word,
    Long,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpecialRegister {
    Mach,
    Macl,
    Pr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlRegister {
    Status,
    Gbr,
    Vbr,
}

/// Minimal architectural state for an SH-2 CPU.
///
/// `pc` is represented as the address of the instruction that will be fetched next. This differs
/// from the manual's internal pipeline notation, so PC-relative branch targets are calculated from
/// `pc + 4` in the decoder.
#[derive(Debug, Clone, PartialEq, Eq)]
#[derive(langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Sh2Cpu {
    endianness: Sh2Endianness,
    data_alignment_policy: Sh2DataAlignmentPolicy,
    registers: [u32; 16],
    pc: u32,
    pr: u32,
    gbr: u32,
    vbr: u32,
    sr: u32,
    mach: u32,
    macl: u32,
    pending_branch_target: Option<u32>,
    instructions_retired: u64,
    core_cycles_elapsed: u64,
    maskable_interrupt_inhibit_steps: u8,
    exception_entry_faulted: bool,
    sleeping: bool,
    sleep_resume_instruction_address: Option<u32>,
}

impl Default for Sh2Cpu {
    fn default() -> Self {
        Self::new(Sh2Endianness::Big)
    }
}

impl Sh2Cpu {
    pub const fn new(endianness: Sh2Endianness) -> Self {
        Self::new_with_data_alignment_policy(endianness, Sh2DataAlignmentPolicy::Strict)
    }

    /// Creates an SH-2 with an explicit board-owned data-alignment policy.
    ///
    /// This does not relax instruction-fetch alignment. The non-default policy is reserved for
    /// boards that provide compatibility evidence for a derivative-specific data-access behavior.
    pub const fn new_with_data_alignment_policy(
        endianness: Sh2Endianness,
        data_alignment_policy: Sh2DataAlignmentPolicy,
    ) -> Self {
        Self {
            endianness,
            data_alignment_policy,
            registers: [0; 16],
            pc: 0,
            pr: 0,
            gbr: 0,
            vbr: 0,
            sr: SR_RESET_VALUE,
            mach: 0,
            macl: 0,
            pending_branch_target: None,
            instructions_retired: 0,
            core_cycles_elapsed: 0,
            maskable_interrupt_inhibit_steps: 0,
            exception_entry_faulted: false,
            sleeping: false,
            sleep_resume_instruction_address: None,
        }
    }

    pub const fn endianness(&self) -> Sh2Endianness {
        self.endianness
    }

    pub const fn data_alignment_policy(&self) -> Sh2DataAlignmentPolicy {
        self.data_alignment_policy
    }

    /// Restores the architectural reset state and sets the board-provided reset entry point.
    pub fn reset(&mut self, entry_point: u32) -> Result<(), Sh2ProgramCounterError> {
        Self::validate_program_counter(entry_point)?;
        let endianness = self.endianness;
        let data_alignment_policy = self.data_alignment_policy;
        *self = Self::new_with_data_alignment_policy(endianness, data_alignment_policy);
        self.pc = entry_point;
        Ok(())
    }

    pub const fn pc(&self) -> u32 {
        self.pc
    }

    /// Repositions execution and discards any pending branch or SLEEP-resume state.
    pub fn set_pc(&mut self, pc: u32) -> Result<(), Sh2ProgramCounterError> {
        Self::validate_program_counter(pc)?;
        self.pc = pc;
        self.pending_branch_target = None;
        self.sleeping = false;
        self.sleep_resume_instruction_address = None;
        Ok(())
    }

    pub const fn pr(&self) -> u32 {
        self.pr
    }

    pub fn set_pr(&mut self, value: u32) {
        self.pr = value;
    }

    pub const fn gbr(&self) -> u32 {
        self.gbr
    }

    pub fn set_gbr(&mut self, value: u32) {
        self.gbr = value;
    }

    pub const fn vbr(&self) -> u32 {
        self.vbr
    }

    pub fn set_vbr(&mut self, value: u32) {
        self.vbr = value;
    }

    pub const fn status_register(&self) -> u32 {
        self.sr
    }

    pub fn set_status_register(&mut self, value: u32) {
        self.sr = value & SR_WRITABLE_MASK;
    }

    pub const fn t(&self) -> bool {
        self.sr & SR_T != 0
    }

    pub fn set_t(&mut self, value: bool) {
        if value {
            self.sr |= SR_T;
        } else {
            self.sr &= !SR_T;
        }
    }

    fn q(&self) -> bool {
        self.sr & SR_Q != 0
    }

    fn set_q(&mut self, value: bool) {
        if value {
            self.sr |= SR_Q;
        } else {
            self.sr &= !SR_Q;
        }
    }

    fn m(&self) -> bool {
        self.sr & SR_M != 0
    }

    fn set_m(&mut self, value: bool) {
        if value {
            self.sr |= SR_M;
        } else {
            self.sr &= !SR_M;
        }
    }

    fn saturation_enabled(&self) -> bool {
        self.sr & SR_S != 0
    }

    fn mac_as_u64(&self) -> u64 {
        (u64::from(self.mach) << 32) | u64::from(self.macl)
    }

    fn set_mac_from_u64(&mut self, value: u64) {
        self.mach = (value >> 32) as u32;
        self.macl = value as u32;
    }

    fn signed_mac_48(&self) -> i64 {
        let value = self.mac_as_u64() & 0x0000_ffff_ffff_ffff;
        if value & 0x0000_8000_0000_0000 != 0 {
            (value | 0xffff_0000_0000_0000) as i64
        } else {
            value as i64
        }
    }

    pub const fn mach(&self) -> u32 {
        self.mach
    }

    pub const fn macl(&self) -> u32 {
        self.macl
    }

    pub fn registers(&self) -> &[u32; 16] {
        &self.registers
    }

    pub fn register(&self, index: usize) -> Result<u32, Sh2RegisterError> {
        self.registers
            .get(index)
            .copied()
            .ok_or(Sh2RegisterError { index })
    }

    pub fn set_register(&mut self, index: usize, value: u32) -> Result<(), Sh2RegisterError> {
        let register = self
            .registers
            .get_mut(index)
            .ok_or(Sh2RegisterError { index })?;
        *register = value;
        Ok(())
    }

    pub const fn instructions_retired(&self) -> u64 {
        self.instructions_retired
    }

    /// Returns accumulated documented minimum core cycles from retired instructions and accepted
    /// maskable-interrupt entries. External bus wait states are intentionally excluded.
    pub const fn core_cycles_elapsed(&self) -> u64 {
        self.core_cycles_elapsed
    }

    pub const fn interrupt_mask_level(&self) -> u8 {
        ((self.sr & SR_INTERRUPT_MASK) >> SR_INTERRUPT_MASK_SHIFT) as u8
    }

    /// Reports whether an LDC-to-SR interlock prevents a maskable interrupt at the next boundary.
    pub const fn maskable_interrupts_inhibited(&self) -> bool {
        self.maskable_interrupt_inhibit_steps != 0
    }

    /// Reports whether an external maskable interrupt of `priority` may enter at this boundary.
    ///
    /// This is a non-mutating eligibility check shared by boards that must resolve an external
    /// vector before asking the CPU to enter. A latched exception-entry fault is ineligible here;
    /// callers that actually service an interrupt still receive the more precise core error.
    pub const fn can_accept_maskable_interrupt(&self, priority: u8) -> bool {
        priority != 0
            && priority <= 15
            && !self.exception_entry_faulted
            && !self.is_in_delay_slot()
            && self.maskable_interrupt_inhibit_steps == 0
            && priority > self.interrupt_mask_level()
    }

    /// Reports whether a failed exception-stack transaction requires [`Self::reset`] before more
    /// CPU execution can occur.
    pub const fn exception_entry_faulted(&self) -> bool {
        self.exception_entry_faulted
    }

    /// Reports whether SLEEP has stopped ordinary instruction retirement.
    ///
    /// This bounded core leaves that state only when its maskable-interrupt entry succeeds.
    /// NMI and other exception sources are outside this API.
    pub const fn is_sleeping(&self) -> bool {
        self.sleeping
    }

    pub const fn is_in_delay_slot(&self) -> bool {
        self.pending_branch_target.is_some()
    }

    pub const fn pending_branch_target(&self) -> Option<u32> {
        self.pending_branch_target
    }

    /// Services an already-arbitrated maskable interrupt at a legal instruction boundary.
    ///
    /// The caller retains interrupt-source latching and acknowledgement. This method declines an
    /// interrupt while its priority is masked, an LDC-to-SR interlock is active, or the CPU must
    /// first retire a branch delay slot. On acceptance it stores the current next-instruction PC
    /// and SR at `@-R15`, loads the vector from `VBR + vector * 4`, and raises SR.IMASK to the
    /// accepted priority. If the CPU is in SLEEP, a successful entry preserves the SLEEP
    /// instruction address in the frame and records a one-time SLEEP resume transition for RTE.
    /// It never handles NMI.
    ///
    /// The generic bus has no multi-write preflight operation. If either stack write fails, this
    /// core latches an exception-entry fault and rejects all later service or step calls until
    /// reset, rather than continuing after a potentially partial exception frame.
    pub fn service_maskable_interrupt<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        request: Sh2MaskableInterrupt,
    ) -> Result<Option<Sh2InterruptDelivery>, Sh2Error<B::Error>> {
        if self.exception_entry_faulted {
            return Err(Sh2Error::ExceptionEntryFaulted);
        }
        if !self.can_accept_maskable_interrupt(request.priority) {
            return Ok(None);
        }

        let return_pc = self.pc;
        let saved_status_register = self.sr;
        let vector_address = self.vbr.wrapping_add(u32::from(request.vector) * 4);
        let handler_pc = self.read_u32(bus, return_pc, vector_address)?;
        let (stack_pointer_before, stack_pointer_after) =
            self.store_exception_stack_frame(bus, return_pc, return_pc, saved_status_register)?;
        self.sr = (saved_status_register & !SR_INTERRUPT_MASK)
            | (u32::from(request.priority) << SR_INTERRUPT_MASK_SHIFT);
        self.pc = handler_pc;
        self.pending_branch_target = None;
        if self.sleeping {
            self.sleeping = false;
            self.sleep_resume_instruction_address = Some(return_pc);
        }
        self.core_cycles_elapsed = self
            .core_cycles_elapsed
            .wrapping_add(u64::from(SH2_INTERRUPT_ENTRY_MINIMUM_CORE_CYCLES));

        Ok(Some(Sh2InterruptDelivery {
            priority: request.priority,
            vector: request.vector,
            return_pc,
            handler_pc,
            stack_pointer_before,
            stack_pointer_after,
            saved_status_register,
            minimum_core_cycles: SH2_INTERRUPT_ENTRY_MINIMUM_CORE_CYCLES,
        }))
    }

    /// Fetches, decodes, and retires one fixed-width SH-2 instruction.
    pub fn step<B: Sh2Bus>(&mut self, bus: &mut B) -> Result<Sh2Step, Sh2Error<B::Error>> {
        if self.exception_entry_faulted {
            return Err(Sh2Error::ExceptionEntryFaulted);
        }
        if self.sleeping {
            return Err(Sh2Error::Sleeping);
        }
        let pc = self.pc;
        let opcode = self.read_instruction_u16(bus, pc, pc)?;
        let was_delay_slot = self.pending_branch_target.is_some();
        if was_delay_slot && opcode == 0x001b {
            return Err(Sh2Error::UnsupportedSleepDelaySlot { pc });
        }
        if was_delay_slot && Self::is_control_transfer(opcode) {
            return Err(Sh2Error::IllegalDelaySlotInstruction { pc, opcode });
        }

        let flow = self.execute_opcode(bus, pc, opcode)?;
        let sequential_pc = pc.wrapping_add(2);
        let (next_pc, branch_target) = match flow {
            FlowControl::Sequential => (
                self.pending_branch_target.take().unwrap_or(sequential_pc),
                None,
            ),
            FlowControl::Hold => (pc, None),
            FlowControl::ImmediateBranch(target) => (target, Some(target)),
            FlowControl::DelayedBranch(target) => {
                self.pending_branch_target = Some(target);
                (sequential_pc, Some(target))
            }
        };

        let core_cycles = Self::minimum_core_cycles(opcode, flow);
        self.pc = next_pc;
        self.instructions_retired = self.instructions_retired.wrapping_add(1);
        self.core_cycles_elapsed = self
            .core_cycles_elapsed
            .wrapping_add(u64::from(core_cycles));
        self.maskable_interrupt_inhibit_steps =
            self.maskable_interrupt_inhibit_steps.saturating_sub(1);
        Ok(Sh2Step {
            pc,
            opcode,
            was_delay_slot,
            next_pc,
            branch_target,
            core_cycles,
        })
    }

    fn execute_opcode<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        opcode: u16,
    ) -> Result<FlowControl, Sh2Error<B::Error>> {
        let n = ((opcode >> 8) & 0x0f) as usize;
        let m = ((opcode >> 4) & 0x0f) as usize;

        // Every exact and 0xf0ff-masked encoding below belongs to group 0x0 or 0x4; other groups
        // fall through both matches unchanged, so skip them with one test.
        if opcode & 0xb000 == 0 {
            match opcode {
                0x0008 => {
                    self.set_t(false);
                    return Ok(FlowControl::Sequential);
                }
                0x0009 => return Ok(FlowControl::Sequential),
                0x000b => return Ok(FlowControl::DelayedBranch(self.pr)),
                0x002b => {
                    let stack_pointer = self.registers[15];
                    let return_pc = self.read_u32(bus, pc, stack_pointer)?;
                    let restored_status_register =
                        self.read_u32(bus, pc, stack_pointer.wrapping_add(4))?;
                    self.registers[15] = stack_pointer.wrapping_add(8);
                    self.set_status_register(restored_status_register);
                    return Ok(FlowControl::DelayedBranch(return_pc));
                }
                0x0018 => {
                    self.set_t(true);
                    return Ok(FlowControl::Sequential);
                }
                0x0019 => {
                    self.set_q(false);
                    self.set_m(false);
                    self.set_t(false);
                    return Ok(FlowControl::Sequential);
                }
                0x001b => {
                    if self.sleep_resume_instruction_address == Some(pc) {
                        self.sleep_resume_instruction_address = None;
                        return Ok(FlowControl::Sequential);
                    }
                    self.sleeping = true;
                    return Ok(FlowControl::Hold);
                }
                0x0028 => {
                    self.mach = 0;
                    self.macl = 0;
                    return Ok(FlowControl::Sequential);
                }
                _ => {}
            }

            match opcode & 0xf0ff {
                0x000a => {
                    self.registers[n] = self.special_register_value(SpecialRegister::Mach);
                    return Ok(FlowControl::Sequential);
                }
                0x001a => {
                    self.registers[n] = self.special_register_value(SpecialRegister::Macl);
                    return Ok(FlowControl::Sequential);
                }
                0x002a => {
                    self.registers[n] = self.special_register_value(SpecialRegister::Pr);
                    return Ok(FlowControl::Sequential);
                }
                0x0002 => {
                    self.registers[n] = self.status_register();
                    // STC SR exposes the current interrupt mask, so the following instruction stays
                    // in the same interrupt-acceptance window as the architecture requires.
                    self.maskable_interrupt_inhibit_steps = 2;
                    return Ok(FlowControl::Sequential);
                }
                0x0012 => {
                    self.registers[n] = self.gbr();
                    return Ok(FlowControl::Sequential);
                }
                0x0022 => {
                    self.registers[n] = self.vbr();
                    return Ok(FlowControl::Sequential);
                }
                0x0003 => {
                    let target = pc.wrapping_add(4).wrapping_add(self.registers[n]);
                    self.pr = pc.wrapping_add(4);
                    return Ok(FlowControl::DelayedBranch(target));
                }
                0x0023 => {
                    let target = pc.wrapping_add(4).wrapping_add(self.registers[n]);
                    return Ok(FlowControl::DelayedBranch(target));
                }
                0x0029 => {
                    self.registers[n] = u32::from(self.t());
                    return Ok(FlowControl::Sequential);
                }
                0x4002 => {
                    let value = self.special_register_value(SpecialRegister::Mach);
                    self.pre_decrement_store(bus, pc, n, value, DataWidth::Long)?;
                    return Ok(FlowControl::Sequential);
                }
                0x4003 => {
                    let value = self.control_register_value(ControlRegister::Status);
                    self.pre_decrement_store(bus, pc, n, value, DataWidth::Long)?;
                    // STC.L SR exposes the current interrupt mask just like STC SR, so the next
                    // instruction remains in the same interrupt-acceptance window.
                    self.maskable_interrupt_inhibit_steps = 2;
                    return Ok(FlowControl::Sequential);
                }
                0x4013 => {
                    let value = self.control_register_value(ControlRegister::Gbr);
                    self.pre_decrement_store(bus, pc, n, value, DataWidth::Long)?;
                    return Ok(FlowControl::Sequential);
                }
                0x4023 => {
                    let value = self.control_register_value(ControlRegister::Vbr);
                    self.pre_decrement_store(bus, pc, n, value, DataWidth::Long)?;
                    return Ok(FlowControl::Sequential);
                }
                0x4012 => {
                    let value = self.special_register_value(SpecialRegister::Macl);
                    self.pre_decrement_store(bus, pc, n, value, DataWidth::Long)?;
                    return Ok(FlowControl::Sequential);
                }
                0x4022 => {
                    let value = self.special_register_value(SpecialRegister::Pr);
                    self.pre_decrement_store(bus, pc, n, value, DataWidth::Long)?;
                    return Ok(FlowControl::Sequential);
                }
                0x4006 => {
                    self.load_special_register_post_increment(bus, pc, n, SpecialRegister::Mach)?;
                    return Ok(FlowControl::Sequential);
                }
                0x4007 => {
                    self.load_control_register_post_increment(bus, pc, n, ControlRegister::Status)?;
                    return Ok(FlowControl::Sequential);
                }
                0x4017 => {
                    self.load_control_register_post_increment(bus, pc, n, ControlRegister::Gbr)?;
                    return Ok(FlowControl::Sequential);
                }
                0x4027 => {
                    self.load_control_register_post_increment(bus, pc, n, ControlRegister::Vbr)?;
                    return Ok(FlowControl::Sequential);
                }
                0x4016 => {
                    self.load_special_register_post_increment(bus, pc, n, SpecialRegister::Macl)?;
                    return Ok(FlowControl::Sequential);
                }
                0x4026 => {
                    self.load_special_register_post_increment(bus, pc, n, SpecialRegister::Pr)?;
                    return Ok(FlowControl::Sequential);
                }
                0x400a => {
                    self.set_special_register_value(SpecialRegister::Mach, self.registers[n]);
                    return Ok(FlowControl::Sequential);
                }
                0x401a => {
                    self.set_special_register_value(SpecialRegister::Macl, self.registers[n]);
                    return Ok(FlowControl::Sequential);
                }
                0x401b => {
                    let previous = bus
                        .locked_test_and_set_u8(self.registers[n])
                        .map_err(Sh2Error::Bus)?;
                    self.set_t(previous == 0);
                    return Ok(FlowControl::Sequential);
                }
                0x402a => {
                    self.set_special_register_value(SpecialRegister::Pr, self.registers[n]);
                    return Ok(FlowControl::Sequential);
                }
                0x400e => {
                    self.set_status_register(self.registers[n]);
                    // The SH-2 does not accept a maskable interrupt between LDC SR and the following
                    // instruction. The current step consumes one of these two protected boundaries.
                    self.maskable_interrupt_inhibit_steps = 2;
                    return Ok(FlowControl::Sequential);
                }
                0x401e => {
                    self.set_gbr(self.registers[n]);
                    return Ok(FlowControl::Sequential);
                }
                0x402e => {
                    self.set_vbr(self.registers[n]);
                    return Ok(FlowControl::Sequential);
                }
                0x4011 => {
                    self.set_t((self.registers[n] as i32) >= 0);
                    return Ok(FlowControl::Sequential);
                }
                0x4015 => {
                    self.set_t((self.registers[n] as i32) > 0);
                    return Ok(FlowControl::Sequential);
                }
                0x4010 => {
                    self.registers[n] = self.registers[n].wrapping_sub(1);
                    self.set_t(self.registers[n] == 0);
                    return Ok(FlowControl::Sequential);
                }
                0x4000 | 0x4020 => {
                    let value = self.registers[n];
                    self.set_t(value & 0x8000_0000 != 0);
                    self.registers[n] = value << 1;
                    return Ok(FlowControl::Sequential);
                }
                0x4001 => {
                    let value = self.registers[n];
                    self.set_t(value & 1 != 0);
                    self.registers[n] = value >> 1;
                    return Ok(FlowControl::Sequential);
                }
                0x4004 => {
                    let value = self.registers[n];
                    self.set_t(value & 0x8000_0000 != 0);
                    self.registers[n] = value.rotate_left(1);
                    return Ok(FlowControl::Sequential);
                }
                0x4005 => {
                    let value = self.registers[n];
                    self.set_t(value & 1 != 0);
                    self.registers[n] = value.rotate_right(1);
                    return Ok(FlowControl::Sequential);
                }
                0x4021 => {
                    let value = self.registers[n];
                    self.set_t(value & 1 != 0);
                    self.registers[n] = ((value as i32) >> 1) as u32;
                    return Ok(FlowControl::Sequential);
                }
                0x4024 => {
                    let value = self.registers[n];
                    let carry = self.t();
                    self.set_t(value & 0x8000_0000 != 0);
                    self.registers[n] = (value << 1) | u32::from(carry);
                    return Ok(FlowControl::Sequential);
                }
                0x4025 => {
                    let value = self.registers[n];
                    let carry = self.t();
                    self.set_t(value & 1 != 0);
                    self.registers[n] = (value >> 1) | (u32::from(carry) << 31);
                    return Ok(FlowControl::Sequential);
                }
                0x4008 => {
                    self.registers[n] <<= 2;
                    return Ok(FlowControl::Sequential);
                }
                0x4009 => {
                    self.registers[n] >>= 2;
                    return Ok(FlowControl::Sequential);
                }
                0x4018 => {
                    self.registers[n] <<= 8;
                    return Ok(FlowControl::Sequential);
                }
                0x4019 => {
                    self.registers[n] >>= 8;
                    return Ok(FlowControl::Sequential);
                }
                0x4028 => {
                    self.registers[n] <<= 16;
                    return Ok(FlowControl::Sequential);
                }
                0x4029 => {
                    self.registers[n] >>= 16;
                    return Ok(FlowControl::Sequential);
                }
                0x400b => {
                    let target = self.registers[n];
                    self.pr = pc.wrapping_add(4);
                    return Ok(FlowControl::DelayedBranch(target));
                }
                0x402b => return Ok(FlowControl::DelayedBranch(self.registers[n])),
                _ => {}
            }
        }

        match opcode & 0xf000 {
            0x0000 => self.execute_group_zero(bus, pc, opcode, n, m),
            0x1000 => {
                let displacement = u32::from(opcode & 0x000f) << 2;
                let address = self.registers[n].wrapping_add(displacement);
                self.write_u32(bus, pc, address, self.registers[m])?;
                Ok(FlowControl::Sequential)
            }
            0x2000 => self.execute_group_two(bus, pc, opcode, n, m),
            0x3000 => self.execute_group_three(opcode, n, m),
            0x4000 if opcode & 0x000f == 0x000f => {
                self.execute_mac_word(bus, pc, m, n)?;
                Ok(FlowControl::Sequential)
            }
            0x5000 => {
                let displacement = u32::from(opcode & 0x000f) << 2;
                let address = self.registers[m].wrapping_add(displacement);
                self.registers[n] = self.read_u32(bus, pc, address)?;
                Ok(FlowControl::Sequential)
            }
            0x6000 => self.execute_group_six(bus, pc, opcode, n, m),
            0x7000 => {
                self.registers[n] =
                    self.registers[n].wrapping_add(sign_extend_8(opcode as u8) as u32);
                Ok(FlowControl::Sequential)
            }
            0x8000 => self.execute_group_eight(bus, pc, opcode),
            0x9000 => {
                let address = relative_target(pc, i32::from(opcode as u8) << 1);
                self.registers[n] =
                    sign_extend_16(self.read_u16(bus, pc, address, Sh2AccessWidth::Word)?);
                Ok(FlowControl::Sequential)
            }
            0xa000 => Ok(FlowControl::DelayedBranch(relative_target(
                pc,
                sign_extend_12(opcode & 0x0fff) << 1,
            ))),
            0xb000 => {
                self.pr = pc.wrapping_add(4);
                Ok(FlowControl::DelayedBranch(relative_target(
                    pc,
                    sign_extend_12(opcode & 0x0fff) << 1,
                )))
            }
            0xc000 => self.execute_group_twelve(bus, pc, opcode),
            0xd000 => {
                let address = pc
                    .wrapping_add(4)
                    .wrapping_add(u32::from(opcode as u8) << 2)
                    & !3;
                self.registers[n] = self.read_u32(bus, pc, address)?;
                Ok(FlowControl::Sequential)
            }
            0xe000 => {
                self.registers[n] = sign_extend_8(opcode as u8) as u32;
                Ok(FlowControl::Sequential)
            }
            _ => Err(Sh2Error::UnsupportedOpcode { pc, opcode }),
        }
    }

    fn execute_group_zero<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        opcode: u16,
        n: usize,
        m: usize,
    ) -> Result<FlowControl, Sh2Error<B::Error>> {
        match opcode & 0x000f {
            0x4 => self.write_u8(
                bus,
                self.registers[0].wrapping_add(self.registers[n]),
                self.registers[m] as u8,
            )?,
            0x5 => self.write_u16(
                bus,
                pc,
                self.registers[0].wrapping_add(self.registers[n]),
                self.registers[m] as u16,
            )?,
            0x6 => self.write_u32(
                bus,
                pc,
                self.registers[0].wrapping_add(self.registers[n]),
                self.registers[m],
            )?,
            0xc => {
                self.registers[n] = sign_extend_8(
                    self.read_u8(bus, self.registers[0].wrapping_add(self.registers[m]))?,
                ) as u32;
            }
            0xd => {
                self.registers[n] = sign_extend_16(self.read_u16(
                    bus,
                    pc,
                    self.registers[0].wrapping_add(self.registers[m]),
                    Sh2AccessWidth::Word,
                )?);
            }
            0xe => {
                self.registers[n] =
                    self.read_u32(bus, pc, self.registers[0].wrapping_add(self.registers[m]))?;
            }
            0x7 => {
                self.macl = self.registers[n].wrapping_mul(self.registers[m]);
            }
            0xf => self.execute_mac_long(bus, pc, m, n)?,
            _ => return Err(Sh2Error::UnsupportedOpcode { pc, opcode }),
        }
        Ok(FlowControl::Sequential)
    }

    fn execute_group_two<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        opcode: u16,
        n: usize,
        m: usize,
    ) -> Result<FlowControl, Sh2Error<B::Error>> {
        match opcode & 0x000f {
            0x0 => self.write_u8(bus, self.registers[n], self.registers[m] as u8)?,
            0x1 => self.write_u16(bus, pc, self.registers[n], self.registers[m] as u16)?,
            0x2 => self.write_u32(bus, pc, self.registers[n], self.registers[m])?,
            0x4 => self.pre_decrement_store(bus, pc, n, self.registers[m], DataWidth::Byte)?,
            0x5 => self.pre_decrement_store(bus, pc, n, self.registers[m], DataWidth::Word)?,
            0x6 => self.pre_decrement_store(bus, pc, n, self.registers[m], DataWidth::Long)?,
            0x7 => {
                let dividend_sign = self.registers[n] & 0x8000_0000 != 0;
                let divisor_sign = self.registers[m] & 0x8000_0000 != 0;
                self.set_q(dividend_sign);
                self.set_m(divisor_sign);
                self.set_t(dividend_sign != divisor_sign);
            }
            0x8 => self.set_t(self.registers[n] & self.registers[m] == 0),
            0x9 => self.registers[n] &= self.registers[m],
            0xa => self.registers[n] ^= self.registers[m],
            0xb => self.registers[n] |= self.registers[m],
            0xc => {
                let differing_bytes = self.registers[n] ^ self.registers[m];
                self.set_t(
                    differing_bytes & 0xff00_0000 == 0
                        || differing_bytes & 0x00ff_0000 == 0
                        || differing_bytes & 0x0000_ff00 == 0
                        || differing_bytes & 0x0000_00ff == 0,
                );
            }
            0xd => {
                let source = self.registers[m];
                let destination = self.registers[n];
                self.registers[n] = (source << 16) | (destination >> 16);
            }
            0xe => {
                self.macl =
                    u32::from(self.registers[n] as u16) * u32::from(self.registers[m] as u16);
            }
            0xf => {
                let product =
                    i32::from(self.registers[n] as i16) * i32::from(self.registers[m] as i16);
                self.macl = product as u32;
            }
            _ => return Err(Sh2Error::UnsupportedOpcode { pc, opcode }),
        }
        Ok(FlowControl::Sequential)
    }

    fn execute_group_three<E>(
        &mut self,
        opcode: u16,
        n: usize,
        m: usize,
    ) -> Result<FlowControl, Sh2Error<E>> {
        let left = self.registers[n];
        let right = self.registers[m];
        match opcode & 0x000f {
            0x0 => self.set_t(left == right),
            0x2 => self.set_t(left >= right),
            0x3 => self.set_t((left as i32) >= (right as i32)),
            0x4 => {
                let old_q = self.q();
                let old_m = self.m();
                let old_t = self.t();
                let q_from_dividend = left & 0x8000_0000 != 0;
                let shifted_dividend = (left << 1) | u32::from(old_t);
                let result = if old_q == old_m {
                    u64::from(shifted_dividend).wrapping_sub(u64::from(right))
                } else {
                    u64::from(shifted_dividend) + u64::from(right)
                };
                self.registers[n] = result as u32;
                self.set_q(q_from_dividend ^ old_m ^ ((result >> 32) & 1 != 0));
                self.set_t(self.q() == old_m);
            }
            0x5 => {
                let product = u64::from(left) * u64::from(right);
                self.mach = (product >> 32) as u32;
                self.macl = product as u32;
            }
            0x6 => self.set_t(left > right),
            0x7 => self.set_t((left as i32) > (right as i32)),
            0x8 => self.registers[n] = left.wrapping_sub(right),
            0xa => {
                let borrow = u64::from(right) + u64::from(self.t());
                self.registers[n] = left.wrapping_sub(borrow as u32);
                self.set_t(u64::from(left) < borrow);
            }
            0xb => {
                let result = left.wrapping_sub(right);
                self.registers[n] = result;
                self.set_t(((left ^ right) & (left ^ result) & 0x8000_0000) != 0);
            }
            0xc => self.registers[n] = left.wrapping_add(right),
            0xd => {
                let product = i64::from(left as i32) * i64::from(right as i32);
                self.mach = (product >> 32) as u32;
                self.macl = product as u32;
            }
            0xe => {
                let sum = u64::from(left) + u64::from(right) + u64::from(self.t());
                self.registers[n] = sum as u32;
                self.set_t(sum > u64::from(u32::MAX));
            }
            0xf => {
                let result = left.wrapping_add(right);
                self.registers[n] = result;
                self.set_t((!(left ^ right) & (left ^ result) & 0x8000_0000) != 0);
            }
            _ => {
                return Err(Sh2Error::UnsupportedOpcode {
                    pc: self.pc,
                    opcode,
                })
            }
        }
        Ok(FlowControl::Sequential)
    }

    /// Executes the SH-2's ordered longword multiply-accumulate reads.
    ///
    /// MAC.L reads and advances Rn before it reads and advances Rm. Keeping those operations
    /// separate preserves the architectural adjacent-read behavior when both operands name the
    /// same register. MAC state is committed only after both source reads complete.
    fn execute_mac_long<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        m: usize,
        n: usize,
    ) -> Result<(), Sh2Error<B::Error>> {
        let first = self.read_u32(bus, pc, self.registers[n])? as i32;
        self.registers[n] = self.registers[n].wrapping_add(4);
        let second = self.read_u32(bus, pc, self.registers[m])? as i32;
        self.registers[m] = self.registers[m].wrapping_add(4);
        let product = i64::from(first) * i64::from(second);

        if self.saturation_enabled() {
            let sum = self.signed_mac_48() + product;
            let saturated = sum.clamp(SH2_MAC_48_MINIMUM, SH2_MAC_48_MAXIMUM);
            self.set_mac_from_u64(saturated as u64);
        } else {
            self.set_mac_from_u64(self.mac_as_u64().wrapping_add(product as u64));
        }
        Ok(())
    }

    /// Executes the SH-2's ordered word multiply-accumulate reads.
    ///
    /// In saturated mode SH-2 changes only MACL; MACH is deliberately preserved. This differs
    /// from the SH-1-only saturation detail that some generalized emulator cores expose.
    fn execute_mac_word<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        m: usize,
        n: usize,
    ) -> Result<(), Sh2Error<B::Error>> {
        let first = self.read_u16(bus, pc, self.registers[n], Sh2AccessWidth::Word)? as i16;
        self.registers[n] = self.registers[n].wrapping_add(2);
        let second = self.read_u16(bus, pc, self.registers[m], Sh2AccessWidth::Word)? as i16;
        self.registers[m] = self.registers[m].wrapping_add(2);
        let product = i64::from(first) * i64::from(second);

        if self.saturation_enabled() {
            let sum = i64::from(self.macl as i32) + product;
            self.macl = if sum < i64::from(i32::MIN) {
                i32::MIN as u32
            } else if sum > i64::from(i32::MAX) {
                i32::MAX as u32
            } else {
                sum as i32 as u32
            };
        } else {
            self.set_mac_from_u64(self.mac_as_u64().wrapping_add(product as u64));
        }
        Ok(())
    }

    fn execute_group_six<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        opcode: u16,
        n: usize,
        m: usize,
    ) -> Result<FlowControl, Sh2Error<B::Error>> {
        match opcode & 0x000f {
            0x0 => self.registers[n] = sign_extend_8(self.read_u8(bus, self.registers[m])?) as u32,
            0x1 => {
                self.registers[n] = sign_extend_16(self.read_u16(
                    bus,
                    pc,
                    self.registers[m],
                    Sh2AccessWidth::Word,
                )?);
            }
            0x2 => self.registers[n] = self.read_u32(bus, pc, self.registers[m])?,
            0x3 => self.registers[n] = self.registers[m],
            0x4 => self.post_increment_load_u8(bus, n, m)?,
            0x5 => self.post_increment_load_u16(bus, pc, n, m)?,
            0x6 => self.post_increment_load_u32(bus, pc, n, m)?,
            0x7 => self.registers[n] = !self.registers[m],
            0x8 => {
                let value = self.registers[m];
                self.registers[n] = (value & 0xffff_0000)
                    | ((value & 0x0000_00ff) << 8)
                    | ((value & 0x0000_ff00) >> 8);
            }
            0x9 => self.registers[n] = self.registers[m].rotate_left(16),
            0xa => {
                let intermediate = 0_u32.wrapping_sub(self.registers[m]);
                let result = intermediate.wrapping_sub(u32::from(self.t()));
                self.registers[n] = result;
                self.set_t(intermediate != 0 || intermediate < result);
            }
            0xb => self.registers[n] = 0_u32.wrapping_sub(self.registers[m]),
            0xc => self.registers[n] = self.registers[m] & 0x0000_00ff,
            0xd => self.registers[n] = self.registers[m] & 0x0000_ffff,
            0xe => self.registers[n] = sign_extend_8(self.registers[m] as u8) as u32,
            0xf => self.registers[n] = sign_extend_16(self.registers[m] as u16),
            _ => return Err(Sh2Error::UnsupportedOpcode { pc, opcode }),
        }
        Ok(FlowControl::Sequential)
    }

    fn execute_group_eight<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        opcode: u16,
    ) -> Result<FlowControl, Sh2Error<B::Error>> {
        // MOV.B/W R0,@(disp,Rn) / @(disp,Rn),R0: 1000 xxx nnnn dddd — Rn in bits 7-4, disp in 3-0.
        let register = ((opcode >> 4) & 0x000f) as usize;
        let displacement = u32::from(opcode & 0x000f);
        match opcode & 0xff00 {
            0x8000 => self.write_u8(
                bus,
                self.registers[register].wrapping_add(displacement),
                self.registers[0] as u8,
            )?,
            0x8100 => self.write_u16(
                bus,
                pc,
                self.registers[register].wrapping_add(displacement << 1),
                self.registers[0] as u16,
            )?,
            0x8400 => {
                self.registers[0] = sign_extend_8(
                    self.read_u8(bus, self.registers[register].wrapping_add(displacement))?,
                ) as u32;
            }
            0x8500 => {
                self.registers[0] = sign_extend_16(self.read_u16(
                    bus,
                    pc,
                    self.registers[register].wrapping_add(displacement << 1),
                    Sh2AccessWidth::Word,
                )?);
            }
            0x8800 => self.set_t(self.registers[0] == sign_extend_8(opcode as u8) as u32),
            0x8900 => {
                if self.t() {
                    return Ok(FlowControl::ImmediateBranch(relative_target(
                        pc,
                        sign_extend_8(opcode as u8) << 1,
                    )));
                }
            }
            0x8b00 => {
                if !self.t() {
                    return Ok(FlowControl::ImmediateBranch(relative_target(
                        pc,
                        sign_extend_8(opcode as u8) << 1,
                    )));
                }
            }
            0x8d00 => {
                if self.t() {
                    return Ok(FlowControl::DelayedBranch(relative_target(
                        pc,
                        sign_extend_8(opcode as u8) << 1,
                    )));
                }
            }
            0x8f00 => {
                if !self.t() {
                    return Ok(FlowControl::DelayedBranch(relative_target(
                        pc,
                        sign_extend_8(opcode as u8) << 1,
                    )));
                }
            }
            _ => return Err(Sh2Error::UnsupportedOpcode { pc, opcode }),
        }
        Ok(FlowControl::Sequential)
    }

    fn execute_group_twelve<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        opcode: u16,
    ) -> Result<FlowControl, Sh2Error<B::Error>> {
        let immediate = opcode as u8;
        let address = self.gbr.wrapping_add(u32::from(immediate));
        match opcode & 0xff00 {
            0xc000 => self.write_u8(bus, address, self.registers[0] as u8)?,
            0xc100 => self.write_u16(
                bus,
                pc,
                self.gbr.wrapping_add(u32::from(immediate) << 1),
                self.registers[0] as u16,
            )?,
            0xc200 => self.write_u32(
                bus,
                pc,
                self.gbr.wrapping_add(u32::from(immediate) << 2),
                self.registers[0],
            )?,
            0xc300 => return self.execute_trapa(bus, pc, immediate),
            0xc400 => self.registers[0] = sign_extend_8(self.read_u8(bus, address)?) as u32,
            0xc500 => {
                self.registers[0] = sign_extend_16(self.read_u16(
                    bus,
                    pc,
                    self.gbr.wrapping_add(u32::from(immediate) << 1),
                    Sh2AccessWidth::Word,
                )?);
            }
            0xc600 => {
                self.registers[0] =
                    self.read_u32(bus, pc, self.gbr.wrapping_add(u32::from(immediate) << 2))?;
            }
            0xc700 => {
                self.registers[0] =
                    (pc.wrapping_add(4) & !3).wrapping_add(u32::from(immediate) << 2)
            }
            0xc800 => self.set_t(self.registers[0] & u32::from(immediate) == 0),
            0xc900 => self.registers[0] &= u32::from(immediate),
            0xca00 => self.registers[0] ^= u32::from(immediate),
            0xcb00 => self.registers[0] |= u32::from(immediate),
            0xcc00 => {
                let address = self.gbr.wrapping_add(self.registers[0]);
                self.set_t(self.read_u8(bus, address)? & immediate == 0);
            }
            0xcd00 => {
                let address = self.gbr.wrapping_add(self.registers[0]);
                let value = self.read_u8(bus, address)?;
                self.write_u8(bus, address, value & immediate)?;
            }
            0xce00 => {
                let address = self.gbr.wrapping_add(self.registers[0]);
                let value = self.read_u8(bus, address)?;
                self.write_u8(bus, address, value ^ immediate)?;
            }
            0xcf00 => {
                let address = self.gbr.wrapping_add(self.registers[0]);
                let value = self.read_u8(bus, address)?;
                self.write_u8(bus, address, value | immediate)?;
            }
            _ => return Err(Sh2Error::UnsupportedOpcode { pc, opcode }),
        }
        Ok(FlowControl::Sequential)
    }

    /// Enters the synchronous `TRAPA #imm` exception without changing SR.IMASK.
    ///
    /// The architectural PC in this core is the next fetch address, so a trap at `pc` must save
    /// `pc + 2`; RTE consequently resumes at the instruction after TRAPA. The vector is resolved
    /// before modifying the exception frame so a rejected vector read cannot leave a partial
    /// stack write in this bounded bus model.
    fn execute_trapa<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        immediate: u8,
    ) -> Result<FlowControl, Sh2Error<B::Error>> {
        let return_pc = pc.wrapping_add(2);
        let saved_status_register = self.sr;
        let vector_address = self.vbr.wrapping_add(u32::from(immediate) << 2);
        let handler_pc = self.read_u32(bus, pc, vector_address)?;
        self.store_exception_stack_frame(bus, pc, return_pc, saved_status_register)?;
        Ok(FlowControl::ImmediateBranch(handler_pc))
    }

    /// Writes the shared SH-2 exception frame in the documented `SR` then return-PC order.
    ///
    /// A generic bus cannot preflight or roll back multi-byte writes. Once an exception-frame
    /// write has failed, execution must stop until reset instead of attempting to continue after
    /// a potentially partial frame. The architectural R15 is only committed after both writes
    /// succeed.
    fn store_exception_stack_frame<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        return_pc: u32,
        saved_status_register: u32,
    ) -> Result<(u32, u32), Sh2Error<B::Error>> {
        let stack_pointer_before = self.registers[15];
        let saved_status_address = stack_pointer_before.wrapping_sub(4);
        let saved_pc_address = saved_status_address.wrapping_sub(4);

        if let Err(error) = self.write_u32(bus, pc, saved_status_address, saved_status_register) {
            self.exception_entry_faulted = true;
            return Err(error);
        }
        if let Err(error) = self.write_u32(bus, pc, saved_pc_address, return_pc) {
            self.exception_entry_faulted = true;
            return Err(error);
        }

        self.registers[15] = saved_pc_address;
        Ok((stack_pointer_before, saved_pc_address))
    }

    fn pre_decrement_store<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        register: usize,
        value: u32,
        width: DataWidth,
    ) -> Result<(), Sh2Error<B::Error>> {
        let bytes = match width {
            DataWidth::Byte => 1,
            DataWidth::Word => 2,
            DataWidth::Long => 4,
        };
        let address = self.registers[register].wrapping_sub(bytes);
        match width {
            DataWidth::Byte => self.write_u8(bus, address, value as u8)?,
            DataWidth::Word => self.write_u16(bus, pc, address, value as u16)?,
            DataWidth::Long => self.write_u32(bus, pc, address, value)?,
        }
        self.registers[register] = address;
        Ok(())
    }

    fn special_register_value(&self, register: SpecialRegister) -> u32 {
        match register {
            SpecialRegister::Mach => self.mach,
            SpecialRegister::Macl => self.macl,
            SpecialRegister::Pr => self.pr,
        }
    }

    fn control_register_value(&self, register: ControlRegister) -> u32 {
        match register {
            ControlRegister::Status => self.status_register(),
            ControlRegister::Gbr => self.gbr(),
            ControlRegister::Vbr => self.vbr(),
        }
    }

    fn set_control_register_value(&mut self, register: ControlRegister, value: u32) {
        match register {
            ControlRegister::Status => self.set_status_register(value),
            ControlRegister::Gbr => self.set_gbr(value),
            ControlRegister::Vbr => self.set_vbr(value),
        }
    }

    fn set_special_register_value(&mut self, register: SpecialRegister, value: u32) {
        match register {
            SpecialRegister::Mach => self.mach = value,
            SpecialRegister::Macl => self.macl = value,
            SpecialRegister::Pr => self.pr = value,
        }
    }

    fn load_special_register_post_increment<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        register: usize,
        destination: SpecialRegister,
    ) -> Result<(), Sh2Error<B::Error>> {
        let address = self.registers[register];
        let value = self.read_u32(bus, pc, address)?;
        self.set_special_register_value(destination, value);
        self.registers[register] = address.wrapping_add(4);
        Ok(())
    }

    fn load_control_register_post_increment<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        register: usize,
        destination: ControlRegister,
    ) -> Result<(), Sh2Error<B::Error>> {
        let address = self.registers[register];
        let value = self.read_u32(bus, pc, address)?;
        self.set_control_register_value(destination, value);
        self.registers[register] = address.wrapping_add(4);
        if destination == ControlRegister::Status {
            self.maskable_interrupt_inhibit_steps = 2;
        }
        Ok(())
    }

    fn post_increment_load_u8<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        n: usize,
        m: usize,
    ) -> Result<(), Sh2Error<B::Error>> {
        let address = self.registers[m];
        self.registers[n] = sign_extend_8(self.read_u8(bus, address)?) as u32;
        if n != m {
            self.registers[m] = address.wrapping_add(1);
        }
        Ok(())
    }

    fn post_increment_load_u16<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        n: usize,
        m: usize,
    ) -> Result<(), Sh2Error<B::Error>> {
        let address = self.registers[m];
        self.registers[n] =
            sign_extend_16(self.read_u16(bus, pc, address, Sh2AccessWidth::Word)?);
        if n != m {
            self.registers[m] = address.wrapping_add(2);
        }
        Ok(())
    }

    fn post_increment_load_u32<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        pc: u32,
        n: usize,
        m: usize,
    ) -> Result<(), Sh2Error<B::Error>> {
        let address = self.registers[m];
        self.registers[n] = self.read_u32(bus, pc, address)?;
        if n != m {
            self.registers[m] = address.wrapping_add(4);
        }
        Ok(())
    }

    fn read_u8<B: Sh2Bus>(&self, bus: &mut B, address: u32) -> Result<u8, Sh2Error<B::Error>> {
        bus.read_u8(address).map_err(Sh2Error::Bus)
    }

    fn fetch_u8<B: Sh2Bus>(&self, bus: &mut B, address: u32) -> Result<u8, Sh2Error<B::Error>> {
        bus.fetch_u8(address).map_err(Sh2Error::Bus)
    }

    fn write_u8<B: Sh2Bus>(
        &self,
        bus: &mut B,
        address: u32,
        value: u8,
    ) -> Result<(), Sh2Error<B::Error>> {
        bus.write_u8(address, value).map_err(Sh2Error::Bus)
    }

    fn read_u16<B: Sh2Bus>(
        &self,
        bus: &mut B,
        pc: u32,
        address: u32,
        width: Sh2AccessWidth,
    ) -> Result<u16, Sh2Error<B::Error>> {
        if width == Sh2AccessWidth::Instruction
            || self.data_alignment_policy == Sh2DataAlignmentPolicy::Strict
        {
            Self::require_alignment(pc, address, width)?;
        }
        if width == Sh2AccessWidth::Instruction {
            if let Some(value) = bus
                .fetch_u16(address, self.endianness)
                .map_err(Sh2Error::Bus)?
            {
                return Ok(value);
            }
        } else if let Some(value) = bus
            .read_u16(address, self.endianness)
            .map_err(Sh2Error::Bus)?
        {
            return Ok(value);
        }
        let (first, second) = if width == Sh2AccessWidth::Instruction {
            (
                self.fetch_u8(bus, address)?,
                self.fetch_u8(bus, address.wrapping_add(1))?,
            )
        } else {
            (
                self.read_u8(bus, address)?,
                self.read_u8(bus, address.wrapping_add(1))?,
            )
        };
        Ok(match self.endianness {
            Sh2Endianness::Big => u16::from_be_bytes([first, second]),
            Sh2Endianness::Little => u16::from_le_bytes([first, second]),
        })
    }

    /// Reads one 16-bit instruction word through the instruction view.
    ///
    /// SH-2 opcodes are fixed-width today, but future decode paths that need an additional
    /// instruction word must use this boundary rather than a guest data read.
    ///
    /// The aligned word transaction is tried inline because every step fetches; the ordered
    /// byte-pair fallback of [`Self::read_u16`] stays out of line.
    #[inline(always)]
    fn read_instruction_u16<B: Sh2Bus>(
        &self,
        bus: &mut B,
        pc: u32,
        address: u32,
    ) -> Result<u16, Sh2Error<B::Error>> {
        Self::require_alignment(pc, address, Sh2AccessWidth::Instruction)?;
        if let Some(value) = bus
            .fetch_u16(address, self.endianness)
            .map_err(Sh2Error::Bus)?
        {
            return Ok(value);
        }
        self.fetch_instruction_byte_pair(bus, address)
    }

    /// The ordered instruction byte-pair fetch used when the bus declines the word transaction.
    #[inline(never)]
    fn fetch_instruction_byte_pair<B: Sh2Bus>(
        &self,
        bus: &mut B,
        address: u32,
    ) -> Result<u16, Sh2Error<B::Error>> {
        let first = self.fetch_u8(bus, address)?;
        let second = self.fetch_u8(bus, address.wrapping_add(1))?;
        Ok(match self.endianness {
            Sh2Endianness::Big => u16::from_be_bytes([first, second]),
            Sh2Endianness::Little => u16::from_le_bytes([first, second]),
        })
    }

    fn write_u16<B: Sh2Bus>(
        &self,
        bus: &mut B,
        pc: u32,
        address: u32,
        value: u16,
    ) -> Result<(), Sh2Error<B::Error>> {
        if self.data_alignment_policy == Sh2DataAlignmentPolicy::Strict {
            Self::require_alignment(pc, address, Sh2AccessWidth::Word)?;
        }
        if bus
            .write_u16(address, value, self.endianness)
            .map_err(Sh2Error::Bus)?
        {
            return Ok(());
        }
        let bytes = match self.endianness {
            Sh2Endianness::Big => value.to_be_bytes(),
            Sh2Endianness::Little => value.to_le_bytes(),
        };
        self.write_u8(bus, address, bytes[0])?;
        self.write_u8(bus, address.wrapping_add(1), bytes[1])
    }

    fn read_u32<B: Sh2Bus>(
        &self,
        bus: &mut B,
        pc: u32,
        address: u32,
    ) -> Result<u32, Sh2Error<B::Error>> {
        if self.data_alignment_policy == Sh2DataAlignmentPolicy::Strict {
            Self::require_alignment(pc, address, Sh2AccessWidth::Long)?;
        }
        if let Some(value) = bus
            .read_u32(address, self.endianness)
            .map_err(Sh2Error::Bus)?
        {
            return Ok(value);
        }
        let bytes = [
            self.read_u8(bus, address)?,
            self.read_u8(bus, address.wrapping_add(1))?,
            self.read_u8(bus, address.wrapping_add(2))?,
            self.read_u8(bus, address.wrapping_add(3))?,
        ];
        Ok(match self.endianness {
            Sh2Endianness::Big => u32::from_be_bytes(bytes),
            Sh2Endianness::Little => u32::from_le_bytes(bytes),
        })
    }

    fn write_u32<B: Sh2Bus>(
        &self,
        bus: &mut B,
        pc: u32,
        address: u32,
        value: u32,
    ) -> Result<(), Sh2Error<B::Error>> {
        if self.data_alignment_policy == Sh2DataAlignmentPolicy::Strict {
            Self::require_alignment(pc, address, Sh2AccessWidth::Long)?;
        }
        if bus
            .write_u32(address, value, self.endianness)
            .map_err(Sh2Error::Bus)?
        {
            return Ok(());
        }
        let bytes = match self.endianness {
            Sh2Endianness::Big => value.to_be_bytes(),
            Sh2Endianness::Little => value.to_le_bytes(),
        };
        for (offset, byte) in bytes.into_iter().enumerate() {
            self.write_u8(bus, address.wrapping_add(offset as u32), byte)?;
        }
        Ok(())
    }

    fn validate_program_counter(pc: u32) -> Result<(), Sh2ProgramCounterError> {
        if pc & 1 == 0 {
            Ok(())
        } else {
            Err(Sh2ProgramCounterError::Unaligned { pc })
        }
    }

    fn require_alignment<E>(
        pc: u32,
        address: u32,
        width: Sh2AccessWidth,
    ) -> Result<(), Sh2Error<E>> {
        let alignment_mask = match width {
            Sh2AccessWidth::Instruction | Sh2AccessWidth::Word => 1,
            Sh2AccessWidth::Long => 3,
        };
        if address & alignment_mask == 0 {
            Ok(())
        } else {
            Err(Sh2Error::AddressMisaligned { pc, address, width })
        }
    }

    fn is_control_transfer(opcode: u16) -> bool {
        matches!(opcode & 0xff00, 0x8900 | 0x8b00 | 0x8d00 | 0x8f00 | 0xc300)
            || matches!(opcode & 0xf000, 0xa000 | 0xb000)
            || matches!(opcode, 0x000b | 0x002b)
            || matches!(opcode & 0xf0ff, 0x0003 | 0x0023 | 0x400b | 0x402b)
    }

    #[inline]
    fn minimum_core_cycles(opcode: u16, flow: FlowControl) -> u8 {
        match MINIMUM_CORE_CYCLES[opcode as usize] {
            CYCLES_BT_BF => {
                if matches!(flow, FlowControl::ImmediateBranch(_)) {
                    3
                } else {
                    1
                }
            }
            CYCLES_BTS_BFS => {
                if matches!(flow, FlowControl::DelayedBranch(_)) {
                    2
                } else {
                    1
                }
            }
            cycles => cycles,
        }
    }

    /// The original ordered decoder, kept to prove [`MINIMUM_CORE_CYCLES`] equivalent.
    #[cfg(test)]
    fn minimum_core_cycles_reference(opcode: u16, flow: FlowControl) -> u8 {
        match opcode {
            0x001b => 3, // SLEEP transition; waiting time is external to the CPU core.
            0x000b => 2, // RTS
            0x002b => 4, // RTE
            _ if opcode & 0xff00 == 0xc300 => SH2_TRAPA_MINIMUM_CORE_CYCLES,
            _ if opcode & 0xf00f == 0x0007 => 2, // MUL.L Rm,Rn
            _ if matches!(opcode & 0xf00f, 0x3005 | 0x300d) => 2, // DMULU.L / DMULS.L
            _ if matches!(opcode & 0xf00f, 0x000f | 0x400f) => 3, // MAC.L / MAC.W
            _ if matches!(opcode & 0xff00, 0xcc00 | 0xcd00 | 0xce00 | 0xcf00) => 3,
            _ if opcode & 0xf0ff == 0x401b => 4, // TAS.B @Rn
            _ if matches!(opcode & 0xf0ff, 0x0003 | 0x0023 | 0x400b | 0x402b) => 2,
            _ if matches!(opcode & 0xf000, 0xa000 | 0xb000) => 2,
            _ if matches!(opcode & 0xff00, 0x8900 | 0x8b00) => {
                if matches!(flow, FlowControl::ImmediateBranch(_)) {
                    3
                } else {
                    1
                }
            }
            _ if matches!(opcode & 0xff00, 0x8d00 | 0x8f00) => {
                if matches!(flow, FlowControl::DelayedBranch(_)) {
                    2
                } else {
                    1
                }
            }
            _ => 1,
        }
    }
}

const CYCLES_BT_BF: u8 = 0x81;
const CYCLES_BTS_BFS: u8 = 0x82;

/// Minimum core cycles per opcode; conditional branches carry a marker resolved by flow.
static MINIMUM_CORE_CYCLES: [u8; 0x1_0000] = build_minimum_core_cycles();

const fn build_minimum_core_cycles() -> [u8; 0x1_0000] {
    let mut table = [1_u8; 0x1_0000];
    let mut index = 0_usize;
    while index < 0x1_0000 {
        table[index] = minimum_core_cycles_base(index as u16);
        index += 1;
    }
    table
}

const fn minimum_core_cycles_base(opcode: u16) -> u8 {
    match opcode {
        0x001b => 3,
        0x000b => 2,
        0x002b => 4,
        _ if opcode & 0xff00 == 0xc300 => SH2_TRAPA_MINIMUM_CORE_CYCLES,
        _ if opcode & 0xf00f == 0x0007 => 2,
        _ if matches!(opcode & 0xf00f, 0x3005 | 0x300d) => 2,
        _ if matches!(opcode & 0xf00f, 0x000f | 0x400f) => 3,
        _ if matches!(opcode & 0xff00, 0xcc00 | 0xcd00 | 0xce00 | 0xcf00) => 3,
        _ if opcode & 0xf0ff == 0x401b => 4,
        _ if matches!(opcode & 0xf0ff, 0x0003 | 0x0023 | 0x400b | 0x402b) => 2,
        _ if matches!(opcode & 0xf000, 0xa000 | 0xb000) => 2,
        _ if matches!(opcode & 0xff00, 0x8900 | 0x8b00) => CYCLES_BT_BF,
        _ if matches!(opcode & 0xff00, 0x8d00 | 0x8f00) => CYCLES_BTS_BFS,
        _ => 1,
    }
}

fn sign_extend_8(value: u8) -> i32 {
    i32::from(value as i8)
}

fn sign_extend_16(value: u16) -> u32 {
    i32::from(value as i16) as u32
}

fn sign_extend_12(value: u16) -> i32 {
    let value = value & 0x0fff;
    if value & 0x0800 == 0 {
        i32::from(value)
    } else {
        i32::from(value | 0xf000) - 0x1_0000
    }
}

fn relative_target(pc: u32, doubled_displacement: i32) -> u32 {
    pc.wrapping_add(4).wrapping_add(doubled_displacement as u32)
}

impl Sh2Cpu {
    /// [`Self::step`] with the instruction word served from `cache` when the bus allows it.
    ///
    /// Architecturally identical to [`Self::step`]: a hit is used only when the bus reports the
    /// PC cacheable and its code epoch is unchanged since the entry was filled. This runs the
    /// unchanged `step` over a fetch-intercepting bus wrapper (a separate monomorphization)
    /// instead of restructuring `step`, because restructuring it, or adding a second caller of
    /// its decode body for the same bus type, measurably slowed the uncached interpreter
    /// (about 15-20% per CPS-3 frame). A disabled cache executes exactly as [`Self::step`].
    pub fn step_with_block_cache<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        cache: &mut crate::Sh2BlockCache,
    ) -> Result<Sh2Step, Sh2Error<B::Error>> {
        // A disabled cache still goes through the (then purely forwarding) wrapper so a board
        // that A/Bs the cache keeps a single interpreter instantiation for both modes.
        let mut cached = crate::block_cache::CachedFetchBus::new(bus, cache, self.pc);
        self.step(&mut cached)
    }

    /// [`Self::step_with_block_cache`] for block-level execution: `block_epoch` is the bus's
    /// [`Sh2Bus::code_cache_epoch`] read once at the start of the caller's block.
    ///
    /// The caller must end its block after any instruction that could advance the epoch (every
    /// such bus mutation is a device access, which block-level callers already break on), so
    /// `block_epoch` always equals the value the bus would report now. Results and cache stats
    /// are identical to [`Self::step_with_block_cache`]; it only skips recomputing the epoch on
    /// every instruction.
    #[inline(always)]
    pub fn step_with_block_cache_in_block<B: Sh2Bus>(
        &mut self,
        bus: &mut B,
        cache: &mut crate::Sh2BlockCache,
        block_epoch: Option<u64>,
    ) -> Result<Sh2Step, Sh2Error<B::Error>> {
        let mut cached =
            crate::block_cache::CachedFetchBus::with_epoch(bus, cache, self.pc, block_epoch);
        self.step(&mut cached)
    }
}

#[cfg(test)]
mod cycle_table_tests {
    use super::{FlowControl, Sh2Cpu};

    #[test]
    fn cycle_table_matches_the_ordered_decoder_for_every_opcode_and_flow() {
        for opcode in 0..=u16::MAX {
            for flow in [
                FlowControl::Sequential,
                FlowControl::Hold,
                FlowControl::ImmediateBranch(0x100),
                FlowControl::DelayedBranch(0x200),
            ] {
                assert_eq!(
                    Sh2Cpu::minimum_core_cycles(opcode, flow),
                    Sh2Cpu::minimum_core_cycles_reference(opcode, flow),
                    "opcode {opcode:#06x} flow {flow:?}"
                );
            }
        }
    }
}
