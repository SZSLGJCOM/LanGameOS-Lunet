//! Bounded CPS-2 Z80 and QSound execution probe.
//!
//! The default constructor models only the independently documented Z80-visible
//! ROM, RAM, bank latch, and disconnected QSound front end. The explicit
//! firmware constructor additionally connects that front end to the existing
//! QSound HLE and the admitted board's sample-ROM region.

#[path = "audio_cpu_state.rs"]
pub(crate) mod state;

use crate::bus::Cps2QSoundSharedRam;
use crate::qsound::{
    CPS2_QSOUND_OUTPUT_CLOCK_DIVISOR, CPS2_QSOUND_OUTPUT_CLOCK_HZ, Cps2QSoundHle, Cps2QSoundMode,
    Cps2QSoundProgram,
};
use crate::regions::Cps2BoardMedia;
pub use crate::timing::{CPS2_AUDIO_CPU_HZ, CPS2_AUDIO_CPU_T_STATES_PER_FRAME};
use lgemu_z80::{Z80Bus, Z80Cpu, Z80StepKind};
use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::sync::Arc;

pub const CPS2_AUDIO_CPU_EXECUTION_PROBE_CONTRACT_ID: &str =
    "langameos.cps2.audio-cpu-execution-probe.v1";
pub const CPS2_AUDIO_CPU_CHECKPOINT_CONTRACT_ID: &str = "langameos.cps2.audio-cpu-checkpoint.v1";
pub const CPS2_AUDIO_CPU_EXECUTION_PROBE_OUTPUT_LABEL: &str = "CPS-2 Z80 execution probe; QSound output requires explicit caller firmware and a caller-owned stereo frame slice";
pub const CPS2_AUDIO_CPU_IRQ_HZ: u64 = 250;
pub const CPS2_AUDIO_CPU_MAX_T_STATES_PER_FRAME: u32 = 140_000;
pub const CPS2_AUDIO_CPU_MAX_STEPS_PER_FRAME: u32 = 50_000;
pub const CPS2_QSOUND_STEREO_CHANNELS: usize = 2;
pub const CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME: usize = 404;

pub type Cps2QSoundStereoSample = [i16; CPS2_QSOUND_STEREO_CHANNELS];

const CPS2_AUDIO_BANKED_ROM_START: usize = 0x10000;
const CPS2_AUDIO_BANK_BYTES: usize = 0x4000;
const CPS2_AUDIO_MINIMUM_ROM_BYTES: usize = CPS2_AUDIO_BANKED_ROM_START + CPS2_AUDIO_BANK_BYTES;
const CPS2_AUDIO_QSOUND_SECONDARY_RAM_BYTES: usize = 0x1000;
const CPS2_QSOUND_SAMPLE_PHASE_DENOMINATOR: u64 =
    CPS2_AUDIO_CPU_HZ * CPS2_QSOUND_OUTPUT_CLOCK_DIVISOR as u64;

/// Exact caller-buffer requirement for the next coupled board frame.
///
/// `phase_numerator_after_frame / phase_denominator` is the retained fractional
/// QSound sample interval after the returned sample frames have been emitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps2QSoundFramePlan {
    pub sample_frames: usize,
    pub phase_numerator_after_frame: u64,
    pub phase_denominator: u64,
}

/// The last complete register transaction observed at the QSound front end.
///
/// A disconnected probe records only the Z80 transaction. A firmware-connected
/// probe also delivers it to the same HLE observed at D007, but this record is
/// still not evidence of audible output or product audio qualification.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Cps2QSoundRegisterWrite {
    pub address: u8,
    pub value: u16,
}

/// One Z80 write to a documented QSound RAM window.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Cps2AudioCpuQSoundRamWrite {
    pub address: u16,
    pub value: u8,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps2AudioCpuExecutionProbeSummary {
    pub frame: u64,
    pub pc: u16,
    pub scheduled_t_states: u32,
    pub executed_t_states: u32,
    pub total_executed_t_states: u64,
    pub steps: u32,
    pub total_steps: u64,
    pub instructions: u32,
    pub total_instructions: u64,
    pub interrupt_edges_scheduled: u32,
    pub interrupts_accepted: u32,
    pub rom_bank: u8,
    pub qsound_commands: u32,
    pub total_qsound_commands: u64,
    pub qsound_sample_frames: u32,
    pub total_qsound_sample_frames: u64,
    pub qsound_sample_phase_numerator: u64,
    pub qsound_sample_phase_denominator: u64,
    pub halted: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2AudioCpuProbeLifecycle {
    ResetApplied,
    ResetAsserted,
    FrameBoundary,
    Halted,
    TerminalFault,
}

impl Cps2AudioCpuExecutionProbeSummary {
    pub fn summary_line(&self) -> String {
        format!(
            "cps2_audio_cpu_probe frame={} pc={:#06x} t_states={}/{} total_t_states={} steps={} total_steps={} instructions={} total_instructions={} irq_edges={} irq_accepted={} bank={} qsound_commands={} total_qsound_commands={} qsound_sample_frames={} total_qsound_sample_frames={} qsound_phase={}/{} halted={}",
            self.frame,
            self.pc,
            self.executed_t_states,
            self.scheduled_t_states,
            self.total_executed_t_states,
            self.steps,
            self.total_steps,
            self.instructions,
            self.total_instructions,
            self.interrupt_edges_scheduled,
            self.interrupts_accepted,
            self.rom_bank,
            self.qsound_commands,
            self.total_qsound_commands,
            self.qsound_sample_frames,
            self.total_qsound_sample_frames,
            self.qsound_sample_phase_numerator,
            self.qsound_sample_phase_denominator,
            self.halted,
        )
    }
}

#[derive(Clone)]

/// Mid-frame audio/QSound driver used by the coupled 68000/Z80 interleave.
/// It is a stack-local session and is not part of the portable checkpoint.
pub(crate) struct Cps2AudioCpuFrameSession {
    next_frame: u64,
    scheduled_t_states: u32,
    execution_target: u32,
    opening_cycle_debt: u32,
    qsound_plan: Option<Cps2QSoundFramePlan>,
    commands_before: u64,
    executed_t_states: u32,
    steps: u32,
    instructions: u32,
    interrupt_edges_scheduled: u32,
    interrupts_accepted: u32,
    qsound_output_cursor: usize,
    board_t_states: u32,
    debt_consumed: bool,
    held_in_reset_from_start: bool,
    wants_output: bool,
}

#[derive(Clone)]
pub struct Cps2AudioCpuExecutionProbe {
    selected_set_id: String,
    media_identity_sha256: [u8; 32],
    cpu: Z80Cpu,
    bus: Cps2AudioCpuBus,
    frame: u64,
    total_executed_t_states: u64,
    total_steps: u64,
    total_instructions: u64,
    irq_t_state_phase: u64,
    qsound_sample_phase_numerator: u64,
    total_qsound_sample_frames: u64,
    cycle_debt: u32,
    reset_asserted: bool,
    fault_reason: Option<String>,
}

/// Opaque in-memory checkpoint for deterministic self-authored fixture replay.
/// It is not a serializable combined CPS-2 board save state.
#[derive(Clone)]
pub struct Cps2AudioCpuCheckpoint {
    probe: Cps2AudioCpuExecutionProbe,
}

impl fmt::Debug for Cps2AudioCpuCheckpoint {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps2AudioCpuCheckpoint")
            .field("contract_id", &CPS2_AUDIO_CPU_CHECKPOINT_CONTRACT_ID)
            .field("selected_set_id", &self.probe.selected_set_id)
            .field("frame", &self.probe.frame)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Cps2AudioCpuExecutionProbe {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps2AudioCpuExecutionProbe")
            .field("selected_set_id", &self.selected_set_id)
            .field("audio_cpu_bytes", &self.bus.program.len())
            .field("frame", &self.frame)
            .field("pc", &self.cpu.state().pc)
            .field("total_executed_t_states", &self.total_executed_t_states)
            .field("total_steps", &self.total_steps)
            .field("total_instructions", &self.total_instructions)
            .field("rom_bank", &self.bus.rom_bank)
            .field("qsound_commands", &self.bus.qsound.command_writes)
            .field("reset_asserted", &self.reset_asserted)
            .field("faulted", &self.fault_reason.is_some())
            .finish_non_exhaustive()
    }
}

impl Cps2AudioCpuExecutionProbe {
    pub(crate) fn rebind_qsound_ram(&mut self, ram: Cps2QSoundSharedRam) {
        self.bus.main_audio_qsound_ram = ram;
    }
    pub fn new(media: &Cps2BoardMedia) -> Result<Self, String> {
        Self::new_with_qsound_shared(media, Cps2QSoundSharedRam::new())
    }

    /// Connects the Z80 front end to the QSound HLE using `program` (a
    /// caller-supplied firmware dump or the builtin tables) and only the
    /// sample-ROM region already bound into `media`.
    pub fn new_with_qsound_firmware(
        media: &Cps2BoardMedia,
        program: impl Into<Cps2QSoundProgram>,
    ) -> Result<Self, String> {
        Self::new_with_qsound_shared_and_firmware(media, Cps2QSoundSharedRam::new(), program.into())
    }

    pub(crate) fn new_with_qsound_shared(
        media: &Cps2BoardMedia,
        qsound_shared_ram: Cps2QSoundSharedRam,
    ) -> Result<Self, String> {
        Self::new_internal(media, qsound_shared_ram, None)
    }

    pub(crate) fn new_with_qsound_shared_and_firmware(
        media: &Cps2BoardMedia,
        qsound_shared_ram: Cps2QSoundSharedRam,
        program: Cps2QSoundProgram,
    ) -> Result<Self, String> {
        let hle = Cps2QSoundHle::new(program, Arc::clone(&media.qsound_samples));
        Self::new_internal(media, qsound_shared_ram, Some(hle))
    }

    fn new_internal(
        media: &Cps2BoardMedia,
        qsound_shared_ram: Cps2QSoundSharedRam,
        qsound_hle: Option<Cps2QSoundHle>,
    ) -> Result<Self, String> {
        if media.audio_cpu.len() < CPS2_AUDIO_MINIMUM_ROM_BYTES {
            return Err(format!(
                "CPS-2 audio CPU region is {} bytes; the execution probe requires at least {CPS2_AUDIO_MINIMUM_ROM_BYTES:#x} bytes for its fixed and first banked ROM windows",
                media.audio_cpu.len()
            ));
        }

        Ok(Self {
            selected_set_id: media.selected_set_id.clone(),
            media_identity_sha256: media.identity_sha256,
            cpu: Z80Cpu::new(),
            bus: Cps2AudioCpuBus::new_internal(
                Arc::clone(&media.audio_cpu),
                qsound_shared_ram,
                qsound_hle,
            ),
            frame: 0,
            total_executed_t_states: 0,
            total_steps: 0,
            total_instructions: 0,
            irq_t_state_phase: 0,
            qsound_sample_phase_numerator: 0,
            total_qsound_sample_frames: 0,
            cycle_debt: 0,
            reset_asserted: false,
            fault_reason: None,
        })
    }

    pub fn selected_set_id(&self) -> &str {
        &self.selected_set_id
    }

    pub const fn media_identity_sha256(&self) -> [u8; 32] {
        self.media_identity_sha256
    }

    pub const fn frame(&self) -> u64 {
        self.frame
    }

    pub const fn pc(&self) -> u16 {
        self.cpu.state().pc
    }

    pub const fn rom_bank(&self) -> u8 {
        self.bus.rom_bank
    }

    /// The live Z80-visible QSound ready/busy status bit.
    ///
    /// A firmware-connected probe reads this from the same HLE instance that
    /// receives D000-D002 writes. A disconnected probe retains the bounded
    /// front-end-only behavior used by existing CPU research fixtures.
    pub fn qsound_dsp_ready(&self) -> bool {
        self.bus.qsound.ready()
    }

    pub fn qsound_output_connected(&self) -> bool {
        self.bus.qsound.hle.is_some()
    }

    /// Table source of the connected QSound device; `None` when disconnected.
    pub fn qsound_mode(&self) -> Option<Cps2QSoundMode> {
        self.bus.qsound.hle.as_ref().map(Cps2QSoundHle::mode)
    }

    /// Identity of the connected QSound table source; `None` when disconnected.
    pub fn qsound_program_identity_sha256(&self) -> Option<[u8; 32]> {
        self.bus
            .qsound
            .hle
            .as_ref()
            .map(Cps2QSoundHle::program_identity_sha256)
    }

    /// Returns the exact number of stereo sample frames required by the next
    /// board frame without advancing any CPU or device state.
    pub fn next_qsound_frame_plan(&self) -> Result<Cps2QSoundFramePlan, String> {
        if !self.qsound_output_connected() {
            return Err(
                "CPS-2 QSound output is not connected; construct the probe with a QSound table source"
                    .to_owned(),
            );
        }
        qsound_frame_plan(self.qsound_sample_phase_numerator)
    }

    pub const fn last_qsound_register_write(&self) -> Option<Cps2QSoundRegisterWrite> {
        self.bus.qsound.last_register_write
    }

    pub const fn total_qsound_commands(&self) -> u64 {
        self.bus.qsound.command_writes
    }

    /// Number of Z80 writes observed in the 4 KiB Q RAM shared with the
    /// main 68000 (`0xc000..=0xcfff` on the Z80).
    pub const fn total_main_audio_qsound_ram_writes(&self) -> u64 {
        self.bus.main_audio_qsound_ram_write_count
    }

    pub const fn last_main_audio_qsound_ram_write(&self) -> Option<Cps2AudioCpuQSoundRamWrite> {
        self.bus.last_main_audio_qsound_ram_write
    }

    /// Number of Z80 writes observed in the separate QSound-local 4 KiB RAM
    /// window (`0xf000..=0xffff`). This window is not mapped into the main
    /// 68000's `0x618000..=0x619fff` aperture.
    pub const fn total_secondary_qsound_ram_writes(&self) -> u64 {
        self.bus.secondary_qsound_ram_write_count
    }

    pub const fn last_secondary_qsound_ram_write(&self) -> Option<Cps2AudioCpuQSoundRamWrite> {
        self.bus.last_secondary_qsound_ram_write
    }

    /// Reads one byte of the Z80-only secondary QSound RAM for bounded
    /// research diagnostics. It exposes no ROM, key, or sample data.
    pub fn secondary_qsound_ram_byte(&self, offset: usize) -> Option<u8> {
        self.bus.secondary_qsound_ram.get(offset).copied()
    }

    pub fn lifecycle(&self) -> Cps2AudioCpuProbeLifecycle {
        if self.fault_reason.is_some() {
            Cps2AudioCpuProbeLifecycle::TerminalFault
        } else if self.reset_asserted {
            Cps2AudioCpuProbeLifecycle::ResetAsserted
        } else if self.cpu.state().halted {
            Cps2AudioCpuProbeLifecycle::Halted
        } else if self.frame == 0 {
            Cps2AudioCpuProbeLifecycle::ResetApplied
        } else {
            Cps2AudioCpuProbeLifecycle::FrameBoundary
        }
    }

    pub fn checkpoint(&self) -> Result<Cps2AudioCpuCheckpoint, String> {
        if let Some(reason) = self.fault_reason() {
            return Err(format!(
                "cannot checkpoint a terminally faulted CPS-2 audio CPU probe: {reason}"
            ));
        }
        Ok(Cps2AudioCpuCheckpoint {
            probe: self.clone(),
        })
    }

    pub fn restore_checkpoint(
        &mut self,
        checkpoint: &Cps2AudioCpuCheckpoint,
    ) -> Result<(), String> {
        if self.selected_set_id != checkpoint.probe.selected_set_id
            || self.media_identity_sha256 != checkpoint.probe.media_identity_sha256
        {
            return Err(
                "CPS-2 audio CPU checkpoint belongs to different admitted media".to_owned(),
            );
        }
        if !self
            .bus
            .qsound
            .checkpoint_compatible_with(&checkpoint.probe.bus.qsound)
        {
            return Err(
                "CPS-2 audio CPU checkpoint belongs to a different QSound firmware binding or wiring mode"
                    .to_owned(),
            );
        }
        *self = checkpoint.probe.clone();
        Ok(())
    }

    pub fn fault_reason(&self) -> Option<&str> {
        self.fault_reason.as_deref()
    }

    /// Whether the last board sampling point held the Z80's active-low reset
    /// input asserted. This is a bounded research diagnostic only.
    pub const fn reset_asserted(&self) -> bool {
        self.reset_asserted
    }

    pub fn run_frame(&mut self) -> Result<Cps2AudioCpuExecutionProbeSummary, String> {
        if self.qsound_output_connected() {
            return Err(
                "CPS-2 audio CPU probe has QSound output connected; use run_frame_with_qsound_output with the exact caller-owned stereo slice"
                    .to_owned(),
            );
        }
        self.run_frame_guarded(false, None)
    }

    /// Advances one board frame while rendering the firmware-connected QSound
    /// device into an exact-size caller-owned stereo slice.
    ///
    /// The HLE advances in Z80 instruction-granular time: retained cycle debt
    /// is rendered first, then each completed instruction advances only the
    /// portion of the fixed board frame it covers. D007 therefore observes the
    /// same HLE state that D000-D002 mutate. Call `next_qsound_frame_plan`
    /// before this method and pass exactly `sample_frames` elements. The caller
    /// slice is changed only after the complete audio frame succeeds.
    pub fn run_frame_with_qsound_output(
        &mut self,
        output: &mut [Cps2QSoundStereoSample],
    ) -> Result<Cps2AudioCpuExecutionProbeSummary, String> {
        if let Some(reason) = self.fault_reason() {
            return Err(format!(
                "CPS-2 audio CPU execution probe is in a terminal fault state: {reason}"
            ));
        }
        let plan = self.next_qsound_frame_plan()?;
        if output.len() != plan.sample_frames {
            return Err(format!(
                "CPS-2 QSound frame requires exactly {} stereo sample frames at phase {}/{}; caller supplied {}",
                plan.sample_frames,
                self.qsound_sample_phase_numerator,
                plan.phase_denominator,
                output.len()
            ));
        }
        let mut staged_output =
            [[0_i16; CPS2_QSOUND_STEREO_CHANNELS]; CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME];
        let staged_output = &mut staged_output[..plan.sample_frames];
        let summary = self.run_frame_guarded(false, Some(staged_output))?;
        output.copy_from_slice(staged_output);
        Ok(summary)
    }

    fn run_frame_guarded(
        &mut self,
        reset_asserted: bool,
        output: Option<&mut [Cps2QSoundStereoSample]>,
    ) -> Result<Cps2AudioCpuExecutionProbeSummary, String> {
        if let Some(reason) = self.fault_reason() {
            return Err(format!(
                "CPS-2 audio CPU execution probe is in a terminal fault state: {reason}"
            ));
        }

        self.apply_reset_line(reset_asserted);
        match self.run_frame_inner(output) {
            Ok(summary) => Ok(summary),
            Err(error) => {
                self.fault_reason = Some(error.clone());
                Err(error)
            }
        }
    }


    pub(crate) fn apply_reset_line(&mut self, reset_asserted: bool) {
        if reset_asserted && !self.reset_asserted {
            self.cpu = Z80Cpu::new();
            self.cycle_debt = 0;
        }
        self.reset_asserted = reset_asserted;
    }

    /// Starts a board-frame audio session after the caller has already applied
    /// the sampled Z80 reset line. Used by the standalone frame path and by
    /// the coupled intra-frame interleave.
    pub(crate) fn begin_coupled_frame(
        &mut self,
        reset_asserted: bool,
        wants_output: bool,
    ) -> Result<Cps2AudioCpuFrameSession, String> {
        if let Some(reason) = self.fault_reason() {
            return Err(format!(
                "CPS-2 audio CPU execution probe is in a terminal fault state: {reason}"
            ));
        }
        self.apply_reset_line(reset_asserted);
        match self.start_frame_session(wants_output) {
            Ok(session) => Ok(session),
            Err(error) => {
                self.fault_reason = Some(error.clone());
                Err(error)
            }
        }
    }

    pub(crate) fn catch_up_coupled_frame(
        &mut self,
        session: &mut Cps2AudioCpuFrameSession,
        target_board_t_states: u32,
        output: Option<&mut [Cps2QSoundStereoSample]>,
    ) -> Result<(), String> {
        match self.catch_up_coupled_frame_inner(session, target_board_t_states, output) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.fault_reason = Some(error.clone());
                Err(error)
            }
        }
    }

    pub(crate) fn finish_coupled_frame(
        &mut self,
        mut session: Cps2AudioCpuFrameSession,
        output: Option<&mut [Cps2QSoundStereoSample]>,
    ) -> Result<Cps2AudioCpuExecutionProbeSummary, String> {
        match self.finish_coupled_frame_inner(&mut session, output) {
            Ok(summary) => Ok(summary),
            Err(error) => {
                self.fault_reason = Some(error.clone());
                Err(error)
            }
        }
    }

    fn start_frame_session(
        &mut self,
        wants_output: bool,
    ) -> Result<Cps2AudioCpuFrameSession, String> {
        let next_frame = self
            .frame
            .checked_add(1)
            .ok_or_else(|| "CPS-2 audio CPU frame counter overflow".to_owned())?;
        let scheduled_t_states = CPS2_AUDIO_CPU_T_STATES_PER_FRAME;
        let held_in_reset_from_start = self.reset_asserted;
        if !held_in_reset_from_start {
            self.total_executed_t_states
                .checked_add(u64::from(CPS2_AUDIO_CPU_MAX_T_STATES_PER_FRAME))
                .ok_or_else(|| "CPS-2 audio CPU T-state counter overflow".to_owned())?;
            self.total_steps
                .checked_add(u64::from(CPS2_AUDIO_CPU_MAX_STEPS_PER_FRAME))
                .ok_or_else(|| "CPS-2 audio CPU step counter overflow".to_owned())?;
            self.total_instructions
                .checked_add(u64::from(CPS2_AUDIO_CPU_MAX_STEPS_PER_FRAME))
                .ok_or_else(|| "CPS-2 audio CPU instruction counter overflow".to_owned())?;
        }
        let qsound_plan = if wants_output {
            let plan = qsound_frame_plan(self.qsound_sample_phase_numerator)?;
            if !held_in_reset_from_start {
                self.total_qsound_sample_frames
                    .checked_add(u64::try_from(plan.sample_frames).map_err(|_| {
                        "CPS-2 QSound per-frame sample count does not fit u64".to_owned()
                    })?)
                    .ok_or_else(|| "CPS-2 QSound sample-frame counter overflow".to_owned())?;
            }
            Some(plan)
        } else {
            None
        };
        Ok(Cps2AudioCpuFrameSession {
            next_frame,
            scheduled_t_states,
            execution_target: scheduled_t_states.saturating_sub(self.cycle_debt),
            opening_cycle_debt: self.cycle_debt,
            qsound_plan,
            commands_before: self.bus.qsound.command_writes,
            executed_t_states: 0,
            steps: 0,
            instructions: 0,
            interrupt_edges_scheduled: 0,
            interrupts_accepted: 0,
            qsound_output_cursor: 0,
            board_t_states: 0,
            debt_consumed: false,
            held_in_reset_from_start,
            wants_output,
        })
    }

    fn catch_up_coupled_frame_inner(
        &mut self,
        session: &mut Cps2AudioCpuFrameSession,
        target_board_t_states: u32,
        mut output: Option<&mut [Cps2QSoundStereoSample]>,
    ) -> Result<(), String> {
        let target = target_board_t_states.min(session.scheduled_t_states);
        if session.wants_output != output.is_some() {
            return Err(
                "CPS-2 audio CPU coupled frame output presence changed mid-frame".to_owned(),
            );
        }

        if self.reset_asserted {
            session.debt_consumed = true;
            self.advance_held_reset_board_time(session, target, output.as_deref_mut())?;
            return Ok(());
        }

        if !session.debt_consumed {
            if session.opening_cycle_debt > session.scheduled_t_states {
                return Err(format!(
                    "CPS-2 audio CPU cycle debt {} exceeds the {}-T-state board frame",
                    session.opening_cycle_debt, session.scheduled_t_states
                ));
            }
            if let Some(output) = output.as_deref_mut() {
                self.advance_qsound_t_states(
                    session.opening_cycle_debt,
                    output,
                    &mut session.qsound_output_cursor,
                )?;
            }
            session.board_t_states = session.opening_cycle_debt;
            session.debt_consumed = true;
        }

        let cpu_target = target.saturating_sub(session.opening_cycle_debt);
        while session.executed_t_states < cpu_target
            && session.executed_t_states < session.execution_target
        {
            if session.steps >= CPS2_AUDIO_CPU_MAX_STEPS_PER_FRAME {
                return Err(format!(
                    "CPS-2 audio CPU execution probe exceeded {} steps in frame {}",
                    CPS2_AUDIO_CPU_MAX_STEPS_PER_FRAME, session.next_frame
                ));
            }

            let instruction_pc = self.cpu.state().pc;
            let step = self.cpu.step(&mut self.bus).map_err(|error| {
                format!(
                    "CPS-2 audio CPU execution probe failed at frame {}, PC {instruction_pc:#06x}: {error}",
                    session.next_frame
                )
            })?;
            if step.t_states == 0 {
                return Err(format!(
                    "CPS-2 audio CPU execution probe made no T-state progress at PC {instruction_pc:#06x}"
                ));
            }

            session.executed_t_states = session
                .executed_t_states
                .checked_add(u32::from(step.t_states))
                .ok_or_else(|| "CPS-2 audio CPU frame T-state counter overflow".to_owned())?;
            if session.executed_t_states > CPS2_AUDIO_CPU_MAX_T_STATES_PER_FRAME {
                return Err(format!(
                    "CPS-2 audio CPU execution probe exceeded its {}-T-state frame bound",
                    CPS2_AUDIO_CPU_MAX_T_STATES_PER_FRAME
                ));
            }
            session.steps += 1;
            match step.kind {
                Z80StepKind::Instruction { .. } => session.instructions += 1,
                Z80StepKind::MaskableInterrupt { .. } => session.interrupts_accepted += 1,
                _ => {}
            }

            let irq_edges = self.advance_irq_phase(u32::from(step.t_states))?;
            if irq_edges != 0 {
                self.cpu.request_maskable_interrupt();
                session.interrupt_edges_scheduled = session
                    .interrupt_edges_scheduled
                    .checked_add(irq_edges)
                    .ok_or_else(|| "CPS-2 audio CPU IRQ edge counter overflow".to_owned())?;
            }

            if let Some(output) = output.as_deref_mut() {
                let remaining_board_t_states =
                    session.scheduled_t_states.saturating_sub(session.board_t_states);
                let elapsed_board_t_states =
                    u32::from(step.t_states).min(remaining_board_t_states);
                self.advance_qsound_t_states(
                    elapsed_board_t_states,
                    output,
                    &mut session.qsound_output_cursor,
                )?;
                session.board_t_states = session
                    .board_t_states
                    .checked_add(elapsed_board_t_states)
                    .ok_or_else(|| "CPS-2 QSound board-time counter overflow".to_owned())?;
            } else {
                let board_time = session
                    .opening_cycle_debt
                    .saturating_add(session.executed_t_states)
                    .min(session.scheduled_t_states);
                session.board_t_states = board_time;
            }
        }
        Ok(())
    }

    fn advance_held_reset_board_time(
        &mut self,
        session: &mut Cps2AudioCpuFrameSession,
        target: u32,
        output: Option<&mut [Cps2QSoundStereoSample]>,
    ) -> Result<(), String> {
        let delta = target.saturating_sub(session.board_t_states);
        if delta == 0 {
            return Ok(());
        }
        // Hardware reset holds the Z80; IRQ phase still advances with board
        // time, but no interrupt is requested while the line is asserted.
        let _irq_edges = self.advance_irq_phase(delta)?;
        if let Some(output) = output {
            self.advance_qsound_t_states(delta, output, &mut session.qsound_output_cursor)?;
        }
        session.board_t_states = session
            .board_t_states
            .checked_add(delta)
            .ok_or_else(|| "CPS-2 QSound board-time counter overflow".to_owned())?;
        Ok(())
    }

    fn advance_irq_phase(&mut self, t_states: u32) -> Result<u32, String> {
        let irq_numerator = self
            .irq_t_state_phase
            .checked_add(u64::from(t_states) * CPS2_AUDIO_CPU_IRQ_HZ)
            .ok_or_else(|| "CPS-2 audio CPU IRQ phase overflow".to_owned())?;
        let irq_edges = irq_numerator / CPS2_AUDIO_CPU_HZ;
        self.irq_t_state_phase = irq_numerator % CPS2_AUDIO_CPU_HZ;
        u32::try_from(irq_edges)
            .map_err(|_| "CPS-2 audio CPU IRQ edge count does not fit u32".to_owned())
    }

    fn finish_coupled_frame_inner(
        &mut self,
        session: &mut Cps2AudioCpuFrameSession,
        mut output: Option<&mut [Cps2QSoundStereoSample]>,
    ) -> Result<Cps2AudioCpuExecutionProbeSummary, String> {
        self.catch_up_coupled_frame_inner(
            session,
            session.scheduled_t_states,
            output.as_deref_mut(),
        )?;

        if let (Some(output), Some(plan)) = (output.as_deref(), session.qsound_plan)
            && (session.board_t_states != session.scheduled_t_states
                || session.qsound_output_cursor != output.len()
                || session.qsound_output_cursor != plan.sample_frames
                || self.qsound_sample_phase_numerator != plan.phase_numerator_after_frame)
        {
            return Err(format!(
                "CPS-2 QSound frame scheduling invariant failed: board_t_states={}/{}, samples={}/{}, phase={}/{} expected={}/{}",
                session.board_t_states,
                session.scheduled_t_states,
                session.qsound_output_cursor,
                plan.sample_frames,
                self.qsound_sample_phase_numerator,
                plan.phase_denominator,
                plan.phase_numerator_after_frame,
                plan.phase_denominator
            ));
        }

        let qsound_commands = self
            .bus
            .qsound
            .command_writes
            .checked_sub(session.commands_before)
            .ok_or_else(|| "CPS-2 QSound front-end command counter regressed".to_owned())?;
        let qsound_commands = u32::try_from(qsound_commands)
            .map_err(|_| "CPS-2 per-frame QSound command count does not fit u32".to_owned())?;

        if !session.held_in_reset_from_start {
            self.total_executed_t_states += u64::from(session.executed_t_states);
            self.total_steps += u64::from(session.steps);
            self.total_instructions += u64::from(session.instructions);
            if !self.reset_asserted {
                self.cycle_debt = session
                    .executed_t_states
                    .saturating_sub(session.execution_target);
            }
        }

        self.frame = session.next_frame;
        let qsound_sample_frames = u32::try_from(session.qsound_output_cursor)
            .map_err(|_| "CPS-2 per-frame QSound sample count does not fit u32".to_owned())?;
        self.total_qsound_sample_frames = self
            .total_qsound_sample_frames
            .checked_add(u64::from(qsound_sample_frames))
            .ok_or_else(|| "CPS-2 QSound sample-frame counter overflow".to_owned())?;

        Ok(Cps2AudioCpuExecutionProbeSummary {
            frame: self.frame,
            pc: self.cpu.state().pc,
            scheduled_t_states: session.scheduled_t_states,
            executed_t_states: session.executed_t_states,
            total_executed_t_states: self.total_executed_t_states,
            steps: session.steps,
            total_steps: self.total_steps,
            instructions: session.instructions,
            total_instructions: self.total_instructions,
            interrupt_edges_scheduled: session.interrupt_edges_scheduled,
            interrupts_accepted: session.interrupts_accepted,
            rom_bank: self.bus.rom_bank,
            qsound_commands,
            total_qsound_commands: self.bus.qsound.command_writes,
            qsound_sample_frames,
            total_qsound_sample_frames: self.total_qsound_sample_frames,
            qsound_sample_phase_numerator: self.qsound_sample_phase_numerator,
            qsound_sample_phase_denominator: CPS2_QSOUND_SAMPLE_PHASE_DENOMINATOR,
            halted: self.cpu.state().halted,
        })
    }

    fn run_frame_inner(
        &mut self,
        output: Option<&mut [Cps2QSoundStereoSample]>,
    ) -> Result<Cps2AudioCpuExecutionProbeSummary, String> {
        let mut session = self.start_frame_session(output.is_some())?;
        self.finish_coupled_frame_inner(&mut session, output)
    }

    fn advance_qsound_t_states(
        &mut self,
        t_states: u32,
        output: &mut [Cps2QSoundStereoSample],
        output_cursor: &mut usize,
    ) -> Result<(), String> {
        let numerator = self
            .qsound_sample_phase_numerator
            .checked_add(u64::from(t_states) * u64::from(CPS2_QSOUND_OUTPUT_CLOCK_HZ))
            .ok_or_else(|| "CPS-2 QSound sample phase overflow".to_owned())?;
        let sample_frames = usize::try_from(numerator / CPS2_QSOUND_SAMPLE_PHASE_DENOMINATOR)
            .map_err(|_| "CPS-2 QSound sample count does not fit usize".to_owned())?;
        self.qsound_sample_phase_numerator = numerator % CPS2_QSOUND_SAMPLE_PHASE_DENOMINATOR;
        // Most Z80 steps end inside one output sample; with the device
        // connected, rendering nothing is a no-op.
        if sample_frames == 0 && self.bus.qsound.hle.is_some() {
            return Ok(());
        }

        let end = output_cursor
            .checked_add(sample_frames)
            .ok_or_else(|| "CPS-2 QSound output cursor overflow".to_owned())?;
        let destination = output.get_mut(*output_cursor..end).ok_or_else(|| {
            format!(
                "CPS-2 QSound output slice exhausted after {} stereo sample frames; next interval requires {sample_frames}",
                *output_cursor
            )
        })?;
        self.bus.qsound.render_samples(destination)?;
        *output_cursor = end;
        Ok(())
    }
}

fn qsound_frame_plan(phase_numerator: u64) -> Result<Cps2QSoundFramePlan, String> {
    if phase_numerator >= CPS2_QSOUND_SAMPLE_PHASE_DENOMINATOR {
        return Err(format!(
            "CPS-2 QSound sample phase {phase_numerator} is outside denominator {CPS2_QSOUND_SAMPLE_PHASE_DENOMINATOR}"
        ));
    }
    let numerator = phase_numerator
        .checked_add(
            u64::from(CPS2_AUDIO_CPU_T_STATES_PER_FRAME) * u64::from(CPS2_QSOUND_OUTPUT_CLOCK_HZ),
        )
        .ok_or_else(|| "CPS-2 QSound frame-plan phase overflow".to_owned())?;
    let sample_frames = usize::try_from(numerator / CPS2_QSOUND_SAMPLE_PHASE_DENOMINATOR)
        .map_err(|_| "CPS-2 QSound frame-plan sample count does not fit usize".to_owned())?;
    if sample_frames > CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME {
        return Err(format!(
            "CPS-2 QSound frame plan produced {sample_frames} samples, exceeding its {}-sample bound",
            CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME
        ));
    }
    Ok(Cps2QSoundFramePlan {
        sample_frames,
        phase_numerator_after_frame: numerator % CPS2_QSOUND_SAMPLE_PHASE_DENOMINATOR,
        phase_denominator: CPS2_QSOUND_SAMPLE_PHASE_DENOMINATOR,
    })
}

#[derive(Clone, Debug)]
struct Cps2AudioCpuBus {
    program: Arc<[u8]>,
    main_audio_qsound_ram: Cps2QSoundSharedRam,
    secondary_qsound_ram: Box<[u8; CPS2_AUDIO_QSOUND_SECONDARY_RAM_BYTES]>,
    main_audio_qsound_ram_write_count: u64,
    last_main_audio_qsound_ram_write: Option<Cps2AudioCpuQSoundRamWrite>,
    secondary_qsound_ram_write_count: u64,
    last_secondary_qsound_ram_write: Option<Cps2AudioCpuQSoundRamWrite>,
    rom_bank: u8,
    qsound: Cps2QSoundFrontend,
}

impl Cps2AudioCpuBus {
    fn new_internal(
        program: Arc<[u8]>,
        qsound_shared_ram: Cps2QSoundSharedRam,
        qsound_hle: Option<Cps2QSoundHle>,
    ) -> Self {
        Self {
            program,
            main_audio_qsound_ram: qsound_shared_ram,
            secondary_qsound_ram: Box::new([0; CPS2_AUDIO_QSOUND_SECONDARY_RAM_BYTES]),
            main_audio_qsound_ram_write_count: 0,
            last_main_audio_qsound_ram_write: None,
            secondary_qsound_ram_write_count: 0,
            last_secondary_qsound_ram_write: None,
            rom_bank: 0,
            qsound: Cps2QSoundFrontend::new(qsound_hle),
        }
    }

    fn read_program(&self, offset: usize) -> u8 {
        self.program.get(offset).copied().unwrap_or(0xff)
    }

    fn banked_program_offset(&self, address: u16) -> Option<usize> {
        CPS2_AUDIO_BANKED_ROM_START
            .checked_add(usize::from(self.rom_bank) * CPS2_AUDIO_BANK_BYTES)?
            .checked_add(usize::from(address) - 0x8000)
    }

    fn read_flag_register(&self) -> u8 {
        // D007 exposes the QSound front-end ready state in bit 7 only. The
        // bank register at D003 has no readback role here.
        u8::from(self.qsound.ready()) << 7
    }

    fn write_flag_register(&mut self, value: u8) {
        self.rom_bank = value & 0x0f;
    }
}

impl Z80Bus for Cps2AudioCpuBus {
    type Error = Cps2AudioCpuBusError;

    fn read_memory(&mut self, address: u16) -> Result<u8, Self::Error> {
        let value = match address {
            0x0000..=0x7fff => self.read_program(usize::from(address)),
            0x8000..=0xbfff => self
                .banked_program_offset(address)
                .map_or(0xff, |offset| self.read_program(offset)),
            0xc000..=0xcfff => self
                .main_audio_qsound_ram
                .read(usize::from(address - 0xc000)),
            0xd007 => self.read_flag_register(),
            0xf000..=0xffff => self.secondary_qsound_ram[usize::from(address - 0xf000)],
            _ => 0xff,
        };
        Ok(value)
    }

    fn write_memory(&mut self, address: u16, value: u8) -> Result<(), Self::Error> {
        match address {
            0xc000..=0xcfff => {
                let next_write_count = self
                    .main_audio_qsound_ram_write_count
                    .checked_add(1)
                    .ok_or(Cps2AudioCpuBusError::MainAudioRamWritesExhausted)?;
                self.main_audio_qsound_ram
                    .write(usize::from(address - 0xc000), value);
                self.main_audio_qsound_ram_write_count = next_write_count;
                self.last_main_audio_qsound_ram_write =
                    Some(Cps2AudioCpuQSoundRamWrite { address, value });
            }
            0xd000..=0xd003 => match address & 0x0007 {
                0 => self.qsound.write_data_high(value),
                1 => self.qsound.write_data_low(value),
                2 => self.qsound.submit_host_command(value)?,
                3 => self.write_flag_register(value),
                _ => {}
            },
            0xf000..=0xffff => {
                let next_write_count = self
                    .secondary_qsound_ram_write_count
                    .checked_add(1)
                    .ok_or(Cps2AudioCpuBusError::SecondaryRamWritesExhausted)?;
                self.secondary_qsound_ram[usize::from(address - 0xf000)] = value;
                self.secondary_qsound_ram_write_count = next_write_count;
                self.last_secondary_qsound_ram_write =
                    Some(Cps2AudioCpuQSoundRamWrite { address, value });
            }
            _ => {}
        }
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

/// Z80-owned QSound front-end state.
///
/// Without firmware this retains the historical latch-only research behavior.
/// With firmware, the same HLE instance receives every host byte, supplies the
/// D007 ready bit, and renders the scheduled output intervals.
#[derive(Clone, Debug)]
struct Cps2QSoundFrontend {
    data_high: u8,
    data_low: u8,
    disconnected_ready: bool,
    command_writes: u64,
    last_register_write: Option<Cps2QSoundRegisterWrite>,
    hle: Option<Cps2QSoundHle>,
}

impl Default for Cps2QSoundFrontend {
    fn default() -> Self {
        Self::new(None)
    }
}

impl Cps2QSoundFrontend {
    fn new(hle: Option<Cps2QSoundHle>) -> Self {
        Self {
            data_high: 0,
            data_low: 0,
            disconnected_ready: true,
            command_writes: 0,
            last_register_write: None,
            hle,
        }
    }

    fn ready(&self) -> bool {
        self.hle
            .as_ref()
            .map_or(self.disconnected_ready, Cps2QSoundHle::ready)
    }

    fn write_data_high(&mut self, value: u8) {
        self.data_high = value;
        if let Some(hle) = &mut self.hle {
            hle.write_host_byte(0, value);
        }
    }

    fn write_data_low(&mut self, value: u8) {
        self.data_low = value;
        if let Some(hle) = &mut self.hle {
            hle.write_host_byte(1, value);
        }
    }

    fn submit_host_command(&mut self, address: u8) -> Result<(), Cps2AudioCpuBusError> {
        let next_command_writes = self
            .command_writes
            .checked_add(1)
            .ok_or(Cps2AudioCpuBusError::QSoundCommandLimit)?;
        if let Some(hle) = &mut self.hle {
            hle.write_host_byte(2, address);
        } else {
            self.disconnected_ready = false;
        }
        self.command_writes = next_command_writes;
        self.last_register_write = Some(Cps2QSoundRegisterWrite {
            address,
            value: u16::from_be_bytes([self.data_high, self.data_low]),
        });
        Ok(())
    }

    fn render_samples(&mut self, output: &mut [Cps2QSoundStereoSample]) -> Result<(), String> {
        let hle = self.hle.as_mut().ok_or_else(|| {
            "CPS-2 QSound output is not connected; construct the probe with a QSound table source".to_owned()
        })?;
        hle.render_samples(output);
        Ok(())
    }

    fn checkpoint_compatible_with(&self, other: &Self) -> bool {
        match (&self.hle, &other.hle) {
            (None, None) => true,
            (Some(current), Some(checkpoint)) => current.shares_program_with(checkpoint),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Cps2AudioCpuBusError {
    QSoundCommandLimit,
    MainAudioRamWritesExhausted,
    SecondaryRamWritesExhausted,
}

impl Display for Cps2AudioCpuBusError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::QSoundCommandLimit => {
                formatter.write_str("QSound front-end command counter overflow")
            }
            Self::MainAudioRamWritesExhausted => {
                formatter.write_str("CPS-2 main/audio QSound RAM write counter overflow")
            }
            Self::SecondaryRamWritesExhausted => {
                formatter.write_str("CPS-2 secondary QSound RAM write counter overflow")
            }
        }
    }
}

impl Error for Cps2AudioCpuBusError {}

#[cfg(test)]
mod tests;
