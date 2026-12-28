#[cfg(test)]
use r68k::cpu::{AccessType, Callbacks, Core, Cycles, Exception};
use r68k::cpu::{ConfiguredCore, ProcessingState};
use r68k::interrupts::{AutoInterruptController, InterruptController};
use serde::{Deserialize, Serialize};

use crate::bus::CpsBus;
use crate::cartridge::CpsCartridge;

/// CPS-1 clocks verified by the reference PCB and its raw raster timing.
pub const CPU_CLOCK_HZ: u32 = 10_000_000;
pub const PIXEL_CLOCK_HZ: u32 = 8_000_000;
pub const PIXELS_PER_SCANLINE: u32 = 512;
pub const CPU_CYCLES_PER_SCANLINE: u32 =
    ((CPU_CLOCK_HZ as u64 * PIXELS_PER_SCANLINE as u64) / PIXEL_CLOCK_HZ as u64) as u32;
pub const FRAME_RATE_NUMERATOR: u32 = PIXEL_CLOCK_HZ / PIXELS_PER_SCANLINE;
/// CPS-1 has 262 scanlines; the visible window is 16..240 and vblank begins at 240.
pub const TOTAL_SCANLINES: u32 = 262;
pub const FRAME_RATE_DENOMINATOR: u32 = TOTAL_SCANLINES;
pub const VBLANK_START_SCANLINE: u32 = 240;
pub const CPU_CYCLES_PER_FRAME: u32 = CPU_CYCLES_PER_SCANLINE * TOTAL_SCANLINES;
/// "Dash" B-boards (e.g. Street Fighter II' Champion Edition, MAME `cps1_12MHz`) clock the
/// 68000 at 12 MHz with otherwise unchanged CPS-1 video and audio timing.
pub const CPU_CLOCK_12MHZ_HZ: u32 = 12_000_000;

/// Returns whether the CPS-1 frame scheduler implements the given 68000 clock.
pub const fn main_cpu_clock_is_supported(hz: u32) -> bool {
    hz == CPU_CLOCK_HZ || hz == CPU_CLOCK_12MHZ_HZ
}

/// 68000 cycles per 512-pixel scanline for a supported main clock.
pub const fn m68k_cycles_per_scanline(hz: u32) -> u32 {
    ((hz as u64 * PIXELS_PER_SCANLINE as u64) / PIXEL_CLOCK_HZ as u64) as u32
}
pub const VBLANK_START_CYCLE: u32 = CPU_CYCLES_PER_SCANLINE * VBLANK_START_SCANLINE;
/// Slice count for interleaving 68000 and Z80 during a frame.
pub const FRAME_SLICES: u32 = 8;
/// SF2 services vertical blank through the CPS-1 IPL1 pin, which encodes IRQ level 2.
pub const VBLANK_IRQ_LEVEL: u8 = 2;
const VALID_PENDING_IRQ_MASK: u8 = 0x7f;

/// Maximum number of non-interrupt exception observations retained by a local research run.
///
/// Trap instructions are included deliberately. A real program can use a trap as a normal
/// software-service boundary, but a repeating trap before the first visible frame is also a
/// useful, bounded signal that the local boot path needs investigation. The recorder remains
/// test-only and never changes the exception returned to the CPU core.
#[cfg(test)]
const MAX_RESEARCH_EXCEPTION_OBSERVATIONS: usize = 16;

/// Direction of an address error observed by a local research probe.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CpsResearchMemoryAccess {
    Read,
    Write,
}

#[cfg(test)]
impl From<AccessType> for CpsResearchMemoryAccess {
    fn from(value: AccessType) -> Self {
        match value {
            AccessType::Read => Self::Read,
            AccessType::Write => Self::Write,
        }
    }
}

/// CPU execution state observed when a local research probe receives a CPU exception.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CpsResearchCpuProcessingState {
    Normal,
    Group2Exception,
    Group1Exception,
    Group0Exception,
    Stopped,
    Halted,
}

#[cfg(test)]
impl From<ProcessingState> for CpsResearchCpuProcessingState {
    fn from(value: ProcessingState) -> Self {
        match value {
            ProcessingState::Normal => Self::Normal,
            ProcessingState::Group2Exception => Self::Group2Exception,
            ProcessingState::Group1Exception => Self::Group1Exception,
            ProcessingState::Group0Exception => Self::Group0Exception,
            ProcessingState::Stopped => Self::Stopped,
            ProcessingState::Halted => Self::Halted,
        }
    }
}

/// Sanitized local CPU exception kind.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CpsResearchCpuExceptionKind {
    AddressError {
        fault_address: u32,
        access: CpsResearchMemoryAccess,
        function_code: u32,
        processing_state: CpsResearchCpuProcessingState,
    },
    IllegalInstruction {
        instruction: u16,
        program_counter: u32,
    },
    Trap {
        vector: u8,
    },
    PrivilegeViolation {
        instruction: u16,
        program_counter: u32,
    },
    UnimplementedInstruction {
        instruction: u16,
        program_counter: u32,
        vector: u8,
    },
    Interrupt {
        level: u8,
        vector: u8,
    },
}

/// One local exception observed without changing the normal 68000 exception path.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CpsResearchCpuExceptionObservation {
    pub kind: CpsResearchCpuExceptionKind,
    pub instruction: u16,
    /// Program counter after instruction decoding when the callback observed the fault.
    pub resume_pc: u32,
    pub status_register: u16,
}

/// Aggregate exception counts for a bounded, test-only local research execution.
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CpsResearchCpuExceptionSummary {
    pub total: u64,
    pub address_errors: u64,
    pub illegal_instructions: u64,
    pub traps: u64,
    pub privilege_violations: u64,
    pub unimplemented_instructions: u64,
    pub interrupts: u64,
}

/// Bounded, test-only side-channel for diagnosing local research execution.
///
/// The recorder always returns the original exception to `r68k`, so it never handles, suppresses,
/// or changes the emulated exception. It deliberately remains outside runtime, save-state,
/// rollback, serde, and product APIs.
#[cfg(test)]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CpsResearchCpuExceptionRecorder {
    summary: CpsResearchCpuExceptionSummary,
    observations: Vec<CpsResearchCpuExceptionObservation>,
}

#[cfg(test)]
impl CpsResearchCpuExceptionRecorder {
    pub(crate) fn summary(&self) -> CpsResearchCpuExceptionSummary {
        self.summary
    }

    pub(crate) fn observations(&self) -> &[CpsResearchCpuExceptionObservation] {
        &self.observations
    }

    fn record(&mut self, observation: CpsResearchCpuExceptionObservation) {
        self.summary.total = self.summary.total.saturating_add(1);
        let is_interrupt = match observation.kind {
            CpsResearchCpuExceptionKind::AddressError { .. } => {
                self.summary.address_errors = self.summary.address_errors.saturating_add(1);
                false
            }
            CpsResearchCpuExceptionKind::IllegalInstruction { .. } => {
                self.summary.illegal_instructions =
                    self.summary.illegal_instructions.saturating_add(1);
                false
            }
            CpsResearchCpuExceptionKind::Trap { .. } => {
                self.summary.traps = self.summary.traps.saturating_add(1);
                false
            }
            CpsResearchCpuExceptionKind::PrivilegeViolation { .. } => {
                self.summary.privilege_violations =
                    self.summary.privilege_violations.saturating_add(1);
                false
            }
            CpsResearchCpuExceptionKind::UnimplementedInstruction { .. } => {
                self.summary.unimplemented_instructions =
                    self.summary.unimplemented_instructions.saturating_add(1);
                false
            }
            CpsResearchCpuExceptionKind::Interrupt { .. } => {
                self.summary.interrupts = self.summary.interrupts.saturating_add(1);
                true
            }
        };
        let is_retained_non_interrupt_exception = matches!(
            observation.kind,
            CpsResearchCpuExceptionKind::AddressError { .. }
                | CpsResearchCpuExceptionKind::IllegalInstruction { .. }
                | CpsResearchCpuExceptionKind::Trap { .. }
                | CpsResearchCpuExceptionKind::PrivilegeViolation { .. }
                | CpsResearchCpuExceptionKind::UnimplementedInstruction { .. }
        );
        if !is_interrupt
            && is_retained_non_interrupt_exception
            && self.observations.len() < MAX_RESEARCH_EXCEPTION_OBSERVATIONS
        {
            self.observations.push(observation);
        }
    }
}

#[cfg(test)]
impl Callbacks for CpsResearchCpuExceptionRecorder {
    fn exception_callback(
        &mut self,
        core: &mut impl Core,
        exception: Exception,
    ) -> r68k::cpu::Result<Cycles> {
        let kind = match exception {
            Exception::AddressError {
                address,
                access_type,
                processing_state,
                address_space,
            } => CpsResearchCpuExceptionKind::AddressError {
                fault_address: address,
                access: access_type.into(),
                function_code: address_space.fc(),
                processing_state: processing_state.into(),
            },
            Exception::IllegalInstruction(instruction, program_counter) => {
                CpsResearchCpuExceptionKind::IllegalInstruction {
                    instruction,
                    program_counter,
                }
            }
            Exception::Trap(vector, _) => CpsResearchCpuExceptionKind::Trap { vector },
            Exception::PrivilegeViolation(instruction, program_counter) => {
                CpsResearchCpuExceptionKind::PrivilegeViolation {
                    instruction,
                    program_counter,
                }
            }
            Exception::UnimplementedInstruction(instruction, program_counter, vector) => {
                CpsResearchCpuExceptionKind::UnimplementedInstruction {
                    instruction,
                    program_counter,
                    vector,
                }
            }
            Exception::Interrupt(level, vector) => {
                CpsResearchCpuExceptionKind::Interrupt { level, vector }
            }
        };
        self.record(CpsResearchCpuExceptionObservation {
            kind,
            instruction: core.ir(),
            resume_pc: *core.pc(),
            status_register: core.status_register(),
        });
        Err(exception)
    }
}

#[derive(Default)]
struct StatefulAutoInterruptController {
    controller: AutoInterruptController,
    pending_mask: u8,
}

impl StatefulAutoInterruptController {
    fn new() -> Self {
        Self::default()
    }

    fn request_interrupt(&mut self, level: u8) {
        self.controller.request_interrupt(level);
        self.pending_mask |= 1 << (level - 1);
    }

    fn pending_mask(&self) -> u8 {
        self.pending_mask
    }

    fn restore_pending_mask(&mut self, pending_mask: u8) {
        self.controller = AutoInterruptController::new();
        self.pending_mask = 0;
        for level in 1..=7 {
            if pending_mask & (1 << (level - 1)) != 0 {
                self.request_interrupt(level);
            }
        }
    }
}

impl InterruptController for StatefulAutoInterruptController {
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

/// Motorola 68000 core backed by Musashi-derived [`r68k`].
pub struct Cpu68000 {
    core: ConfiguredCore<StatefulAutoInterruptController, CpsBus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cpu68000State {
    pub pc: u32,
    pub inactive_ssp: u32,
    pub inactive_usp: u32,
    pub ir: u16,
    pub dar: [u32; 16],
    pub s_flag: u32,
    pub irq_level: u8,
    pub int_mask: u32,
    pub x_flag: u32,
    pub c_flag: u32,
    pub v_flag: u32,
    pub n_flag: u32,
    pub prefetch_addr: u32,
    pub prefetch_data: u32,
    pub not_z_flag: u32,
    pub processing_state: u8,
    pub pending_irq_mask: u8,
}

impl Cpu68000State {
    pub(crate) fn validate(&self) -> Result<(), String> {
        decode_processing_state(self.processing_state)?;
        if self.irq_level > 7 {
            return Err(format!(
                "CPS save state has invalid active IRQ level {}",
                self.irq_level
            ));
        }
        if self.int_mask & !0x0700 != 0 {
            return Err(format!(
                "CPS save state has invalid interrupt mask {:#06x}",
                self.int_mask
            ));
        }
        if self.pending_irq_mask & !VALID_PENDING_IRQ_MASK != 0 {
            return Err(format!(
                "CPS save state has invalid pending IRQ mask {:#04x}",
                self.pending_irq_mask
            ));
        }
        Ok(())
    }
}

impl std::fmt::Debug for Cpu68000 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cpu68000")
            .field("pc", &self.core.pc)
            .finish()
    }
}

impl Cpu68000 {
    pub fn new(bus: CpsBus) -> Self {
        Self {
            core: ConfiguredCore::new_with(0, StatefulAutoInterruptController::new(), bus),
        }
    }

    pub fn reset(&mut self, _cart: &CpsCartridge) {
        // `r68k` loads the vectors but leaves the external controller untouched. A board reset
        // must not retain an IRQ line asserted by the previous machine lifetime.
        self.core.int_ctrl.reset_external_devices();
        self.core.irq_level = 0;
        self.core.reset();
    }

    pub fn pc(&self) -> u32 {
        self.core.pc
    }

    pub fn bus(&self) -> &CpsBus {
        &self.core.mem
    }

    pub fn bus_mut(&mut self) -> &mut CpsBus {
        &mut self.core.mem
    }

    pub fn request_vblank_irq(&mut self) {
        self.core.int_ctrl.request_interrupt(VBLANK_IRQ_LEVEL);
    }

    pub fn execute(&mut self, max_cycles: i32) -> u32 {
        if max_cycles <= 0 {
            return 0;
        }
        self.core.execute(max_cycles).0 as u32
    }

    #[cfg(test)]
    pub(crate) fn execute_with_research_exception_recorder(
        &mut self,
        max_cycles: i32,
        recorder: &mut CpsResearchCpuExceptionRecorder,
    ) -> u32 {
        if max_cycles <= 0 {
            return 0;
        }
        self.core.execute_with_state(max_cycles, recorder).0 as u32
    }

    pub fn export_state(&self) -> Cpu68000State {
        Cpu68000State {
            pc: self.core.pc,
            inactive_ssp: self.core.inactive_ssp,
            inactive_usp: self.core.inactive_usp,
            ir: self.core.ir,
            dar: self.core.dar,
            s_flag: self.core.s_flag,
            irq_level: self.core.irq_level,
            int_mask: self.core.int_mask,
            x_flag: self.core.x_flag,
            c_flag: self.core.c_flag,
            v_flag: self.core.v_flag,
            n_flag: self.core.n_flag,
            prefetch_addr: self.core.prefetch_addr,
            prefetch_data: self.core.prefetch_data,
            not_z_flag: self.core.not_z_flag,
            processing_state: encode_processing_state(self.core.processing_state),
            pending_irq_mask: self.core.int_ctrl.pending_mask(),
        }
    }

    pub fn import_state(&mut self, state: &Cpu68000State) -> Result<(), String> {
        state.validate()?;
        self.core.pc = state.pc;
        self.core.inactive_ssp = state.inactive_ssp;
        self.core.inactive_usp = state.inactive_usp;
        self.core.ir = state.ir;
        self.core.dar = state.dar;
        self.core.s_flag = state.s_flag;
        self.core.irq_level = state.irq_level;
        self.core.int_mask = state.int_mask;
        self.core.x_flag = state.x_flag;
        self.core.c_flag = state.c_flag;
        self.core.v_flag = state.v_flag;
        self.core.n_flag = state.n_flag;
        self.core.prefetch_addr = state.prefetch_addr;
        self.core.prefetch_data = state.prefetch_data;
        self.core.not_z_flag = state.not_z_flag;
        self.core.processing_state = decode_processing_state(state.processing_state)?;
        self.core
            .int_ctrl
            .restore_pending_mask(state.pending_irq_mask);
        Ok(())
    }
}

fn encode_processing_state(state: ProcessingState) -> u8 {
    match state {
        ProcessingState::Normal => 0,
        ProcessingState::Group2Exception => 1,
        ProcessingState::Group1Exception => 2,
        ProcessingState::Group0Exception => 3,
        ProcessingState::Stopped => 4,
        ProcessingState::Halted => 5,
    }
}

fn decode_processing_state(value: u8) -> Result<ProcessingState, String> {
    match value {
        0 => Ok(ProcessingState::Normal),
        1 => Ok(ProcessingState::Group2Exception),
        2 => Ok(ProcessingState::Group1Exception),
        3 => Ok(ProcessingState::Group0Exception),
        4 => Ok(ProcessingState::Stopped),
        5 => Ok(ProcessingState::Halted),
        _ => Err(format!(
            "CPS save state has invalid CPU processing state {value}"
        )),
    }
}

impl Clone for Cpu68000 {
    fn clone(&self) -> Self {
        let mut cloned = Self::new(self.core.mem.clone());
        cloned.core.pc = self.core.pc;
        cloned.core.inactive_ssp = self.core.inactive_ssp;
        cloned.core.inactive_usp = self.core.inactive_usp;
        cloned.core.ir = self.core.ir;
        cloned.core.dar = self.core.dar;
        cloned.core.s_flag = self.core.s_flag;
        cloned.core.irq_level = self.core.irq_level;
        cloned.core.int_mask = self.core.int_mask;
        cloned.core.x_flag = self.core.x_flag;
        cloned.core.c_flag = self.core.c_flag;
        cloned.core.v_flag = self.core.v_flag;
        cloned.core.n_flag = self.core.n_flag;
        cloned.core.prefetch_addr = self.core.prefetch_addr;
        cloned.core.prefetch_data = self.core.prefetch_data;
        cloned.core.not_z_flag = self.core.not_z_flag;
        cloned.core.processing_state = self.core.processing_state;
        cloned
            .core
            .int_ctrl
            .restore_pending_mask(self.core.int_ctrl.pending_mask());
        cloned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::write_be32;

    const RESET_SP: u32 = 0x00ff_ff00;
    const RESET_PC: u32 = 0x0000_0200;

    fn cartridge_with_sections(sections: &[(usize, &[u8])], vectors: &[(u8, u32)]) -> CpsCartridge {
        let mut program = vec![0; 0x400];
        write_be32(&mut program, 0, RESET_SP);
        write_be32(&mut program, 4, RESET_PC);
        for &(vector, target) in vectors {
            write_be32(&mut program, usize::from(vector) * 4, target);
        }
        for &(offset, bytes) in sections {
            program[offset..offset + bytes.len()].copy_from_slice(bytes);
        }
        CpsCartridge::from_program_bytes(&program).unwrap()
    }

    fn cpu_with_program(program: &[u8]) -> (CpsCartridge, Cpu68000) {
        let cart = cartridge_with_sections(&[(RESET_PC as usize, program)], &[]);
        let mut cpu = Cpu68000::new(CpsBus::new(cart.clone()));
        cpu.reset(&cart);
        (cart, cpu)
    }

    #[test]
    fn raster_timing_matches_cps1_raw_clock_domain() {
        assert_eq!(
            (FRAME_RATE_NUMERATOR, FRAME_RATE_DENOMINATOR),
            (15_625, 262)
        );
        assert_eq!(CPU_CYCLES_PER_SCANLINE, 640);
        assert_eq!(CPU_CYCLES_PER_FRAME, 167_680);
        assert_eq!(VBLANK_START_CYCLE, 153_600);
        assert_eq!(CPU_CYCLES_PER_FRAME % FRAME_SLICES, 0);
    }

    #[test]
    fn reset_loads_big_endian_vectors_and_clears_pending_irq() {
        let (cart, mut cpu) = cpu_with_program(&[0x4e, 0x71, 0x60, 0xfc]);
        cpu.request_vblank_irq();
        assert_eq!(cpu.export_state().pending_irq_mask, 0b10);

        cpu.reset(&cart);

        let state = cpu.export_state();
        assert_eq!(state.pc, RESET_PC);
        assert_eq!(state.dar[15], RESET_SP);
        assert_eq!(state.int_mask, 0x0700);
        assert_eq!(state.irq_level, 0);
        assert_eq!(state.pending_irq_mask, 0);
    }

    #[test]
    fn cpu_program_writes_big_endian_word_to_canonical_main_ram() {
        // MOVE.W #$1234,$00ff0000.L; BRA.S *
        let (_, mut cpu) =
            cpu_with_program(&[0x33, 0xfc, 0x12, 0x34, 0x00, 0xff, 0x00, 0x00, 0x60, 0xfe]);

        assert!(cpu.execute(1) > 0);

        assert_eq!(cpu.bus().read16(0x00ff_0000), 0x1234);
    }

    #[test]
    fn research_exception_recorder_observes_and_preserves_normal_exception_flow() {
        // MOVE.W #$1234,$00ff0001.L; BRA.S *
        let main = [0x33, 0xfc, 0x12, 0x34, 0x00, 0xff, 0x00, 0x01, 0x60, 0xfe];
        // ADDQ.L #8,A7; RTE -- skip the Group-0 extension before returning normally.
        let handler = [0x50, 0x8f, 0x4e, 0x73];
        let cart = cartridge_with_sections(
            &[(RESET_PC as usize, &main), (0x300, &handler)],
            &[(3, 0x300)],
        );
        let mut cpu = Cpu68000::new(CpsBus::new(cart.clone()));
        cpu.reset(&cart);
        let mut recorder = CpsResearchCpuExceptionRecorder::default();

        assert!(cpu.execute_with_research_exception_recorder(1, &mut recorder) > 0);

        assert_eq!(recorder.summary().total, 1);
        assert_eq!(recorder.summary().address_errors, 1);
        assert_eq!(recorder.summary().interrupts, 0);
        let observation = recorder
            .observations()
            .first()
            .expect("the synthetic odd write must be recorded");
        assert!(matches!(
            observation.kind,
            CpsResearchCpuExceptionKind::AddressError {
                fault_address: 0x00ff_0001,
                access: CpsResearchMemoryAccess::Write,
                function_code: 5,
                processing_state: CpsResearchCpuProcessingState::Normal,
            }
        ));
        assert_eq!(observation.instruction, 0x33fc);
        assert_eq!(observation.resume_pc, RESET_PC + 8);
        assert!(cpu.execute_with_research_exception_recorder(1, &mut recorder) > 0);
        assert!(cpu.execute_with_research_exception_recorder(1, &mut recorder) > 0);
        let state = cpu.export_state();
        assert_eq!(state.processing_state, 0);
        assert_eq!(state.pc, RESET_PC + 8);
        assert_eq!(recorder.summary().total, 1);
    }

    #[test]
    fn research_exception_recorder_retains_a_bounded_trap_sample() {
        // TRAP #0; BRA.S *. The vector handler returns to the instruction after TRAP.
        let main = [0x4e, 0x40, 0x60, 0xfe];
        let handler = [0x4e, 0x73];
        let cart = cartridge_with_sections(
            &[(RESET_PC as usize, &main), (0x300, &handler)],
            &[(32, 0x300)],
        );
        let mut cpu = Cpu68000::new(CpsBus::new(cart.clone()));
        cpu.reset(&cart);
        let mut recorder = CpsResearchCpuExceptionRecorder::default();

        assert!(cpu.execute_with_research_exception_recorder(1, &mut recorder) > 0);

        assert_eq!(recorder.summary().traps, 1);
        let observation = recorder
            .observations()
            .first()
            .expect("the synthetic trap must be retained for local diagnosis");
        assert!(matches!(
            observation.kind,
            CpsResearchCpuExceptionKind::Trap { vector: 32 }
        ));
        assert_eq!(observation.instruction, 0x4e40);
        assert_eq!(observation.resume_pc, RESET_PC + 2);
    }

    #[test]
    fn external_bus_access_uses_the_68000_24_bit_address_width() {
        // MOVE.B #$5a,$01ff0001.L; BRA.S *
        let (_, mut cpu) =
            cpu_with_program(&[0x13, 0xfc, 0x00, 0x5a, 0x01, 0xff, 0x00, 0x01, 0x60, 0xfe]);

        assert!(cpu.execute(1) > 0);

        assert_eq!(cpu.bus().read8(0x00ff_0001), 0x5a);
    }

    #[test]
    fn vblank_irq_uses_level_two_autovector_and_clears_on_acknowledge() {
        // MOVE.W #$2000,SR; BRA.S *
        let main = [0x46, 0xfc, 0x20, 0x00, 0x60, 0xfe];
        // MOVE.B #$77,$00ff0002.L; RTE
        let handler = [0x13, 0xfc, 0x00, 0x77, 0x00, 0xff, 0x00, 0x02, 0x4e, 0x73];
        let cart = cartridge_with_sections(
            &[(RESET_PC as usize, &main), (0x300, &handler)],
            &[(24 + VBLANK_IRQ_LEVEL, 0x300)],
        );
        let mut cpu = Cpu68000::new(CpsBus::new(cart.clone()));
        cpu.reset(&cart);
        cpu.execute(1);
        assert_eq!(cpu.export_state().int_mask, 0);

        cpu.request_vblank_irq();
        assert_eq!(cpu.export_state().pending_irq_mask, 0b10);
        cpu.execute(1);

        let acknowledged = cpu.export_state();
        assert_eq!(acknowledged.pc, 0x300);
        assert_eq!(acknowledged.irq_level, VBLANK_IRQ_LEVEL);
        assert_eq!(acknowledged.pending_irq_mask, 0);

        cpu.execute(1);
        assert_eq!(cpu.bus().read8(0x00ff_0002), 0x77);
    }

    #[test]
    fn illegal_instruction_enters_vector_four_handler() {
        let main = [0x4a, 0xfc];
        let handler = [0x4e, 0x71, 0x60, 0xfc];
        let cart = cartridge_with_sections(
            &[(RESET_PC as usize, &main), (0x300, &handler)],
            &[(4, 0x300)],
        );
        let mut cpu = Cpu68000::new(CpsBus::new(cart.clone()));
        cpu.reset(&cart);

        cpu.execute(1);

        let state = cpu.export_state();
        assert_eq!(state.pc, 0x300);
        assert_eq!(state.dar[15], RESET_SP - 6);
        assert_eq!(state.processing_state, 2);
    }

    #[test]
    fn clone_preserves_cpu_and_pending_irq_but_owns_independent_ram() {
        let (_, mut cpu) = cpu_with_program(&[0x4e, 0x71, 0x60, 0xfc]);
        cpu.bus_mut().write8(0x00ff_0010, 0x42);
        cpu.request_vblank_irq();

        let mut cloned = cpu.clone();
        assert_eq!(cloned.export_state(), cpu.export_state());
        assert_eq!(cloned.bus().read8(0x00ff_0010), 0x42);

        cloned.bus_mut().write8(0x00ff_0010, 0x99);
        assert_eq!(cpu.bus().read8(0x00ff_0010), 0x42);
        assert_eq!(cloned.bus().read8(0x00ff_0010), 0x99);
    }

    #[test]
    fn state_round_trip_preserves_pending_interrupt_state() {
        let (cart, mut source) = cpu_with_program(&[0x4e, 0x71, 0x60, 0xfc]);
        source.execute(1);
        source.request_vblank_irq();
        let state = source.export_state();

        let mut restored = Cpu68000::new(CpsBus::new(cart));
        restored.import_state(&state).unwrap();

        assert_eq!(restored.export_state(), state);
        assert_eq!(restored.core.int_ctrl.highest_priority(), VBLANK_IRQ_LEVEL);
    }

    #[test]
    fn malformed_cpu_state_is_rejected_transactionally() {
        let (_, mut cpu) = cpu_with_program(&[0x4e, 0x71, 0x60, 0xfc]);
        let baseline = cpu.export_state();

        let mut bad_processing_state = baseline.clone();
        bad_processing_state.processing_state = 6;
        let mut bad_active_irq = baseline.clone();
        bad_active_irq.irq_level = 8;
        let mut bad_interrupt_mask = baseline.clone();
        bad_interrupt_mask.int_mask = 0x0800;
        let mut bad_pending_irq = baseline.clone();
        bad_pending_irq.pending_irq_mask = 0x80;

        for invalid in [
            bad_processing_state,
            bad_active_irq,
            bad_interrupt_mask,
            bad_pending_irq,
        ] {
            assert!(cpu.import_state(&invalid).is_err());
            assert_eq!(cpu.export_state(), baseline);
        }
    }

    #[test]
    fn non_positive_cycle_budget_does_not_advance_the_cpu() {
        let (_, mut cpu) = cpu_with_program(&[0x4e, 0x71, 0x60, 0xfc]);
        let pc = cpu.pc();

        assert_eq!(cpu.execute(0), 0);
        assert_eq!(cpu.execute(-1), 0);
        assert_eq!(cpu.pc(), pc);
    }
}
