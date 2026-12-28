//! Z80, QSound front end and audio clock state.
use super::*;
use crate::main_audio_probe::state::Fault;
use sha2::{Digest, Sha256};
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct FrontendState {
    data_high: u8,
    data_low: u8,
    disconnected_ready: bool,
    command_writes: u64,
    last_register_write: Option<Cps2QSoundRegisterWrite>,
    hle: Option<crate::qsound::state::QSoundState>,
}
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct AudioBusState {
    program_digest: [u8; 32],

    main_audio_qsound_ram_write_count: u64,
    last_main_audio_qsound_ram_write: Option<Cps2AudioCpuQSoundRamWrite>,
    secondary_qsound_ram_write_count: u64,
    last_secondary_qsound_ram_write: Option<Cps2AudioCpuQSoundRamWrite>,
    rom_bank: u8,
    #[serde(with = "langameos_codec::serde_array")]
    secondary_qsound_ram: [u8; CPS2_AUDIO_QSOUND_SECONDARY_RAM_BYTES],
    qsound: FrontendState,
}
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct AudioState {
    cpu: Z80Cpu,
    frame: u64,
    total_executed_t_states: u64,
    total_steps: u64,
    total_instructions: u64,
    irq_t_state_phase: u64,
    qsound_sample_phase_numerator: u64,
    total_qsound_sample_frames: u64,
    cycle_debt: u32,
    reset_asserted: bool,
    bus: AudioBusState,
    fault_reason: Option<Fault>,
}
impl Cps2QSoundFrontend {
    fn save_runtime(&self) -> FrontendState {
        FrontendState {
            data_high: self.data_high,
            data_low: self.data_low,
            disconnected_ready: self.disconnected_ready,
            command_writes: self.command_writes,
            last_register_write: self.last_register_write,
            hle: self.hle.as_ref().map(Cps2QSoundHle::save_runtime),
        }
    }
    fn restore_runtime(&mut self, state: FrontendState) -> Result<(), String> {
        match (&mut self.hle, state.hle) {
            (Some(target), Some(saved)) => target.restore_runtime(saved)?,
            (None, None) => {}
            _ => return Err("CPS2 QSound connection mismatch".into()),
        }
        self.data_high = state.data_high;
        self.data_low = state.data_low;
        self.disconnected_ready = state.disconnected_ready;
        self.command_writes = state.command_writes;
        self.last_register_write = state.last_register_write;
        Ok(())
    }
}
impl Cps2AudioCpuBus {
    fn save_runtime(&self) -> AudioBusState {
        AudioBusState {
            program_digest: Sha256::digest(&self.program).into(),
            main_audio_qsound_ram_write_count: self.main_audio_qsound_ram_write_count,
            last_main_audio_qsound_ram_write: self.last_main_audio_qsound_ram_write,
            secondary_qsound_ram_write_count: self.secondary_qsound_ram_write_count,
            last_secondary_qsound_ram_write: self.last_secondary_qsound_ram_write,
            rom_bank: self.rom_bank,
            secondary_qsound_ram: *self.secondary_qsound_ram,
            qsound: self.qsound.save_runtime(),
        }
    }
    fn restore_runtime(&mut self, state: AudioBusState) -> Result<(), String> {
        if state.program_digest != <[u8; 32]>::from(Sha256::digest(&self.program)) {
            return Err("CPS2 state program ROM mismatch".into());
        }
        if state.rom_bank > 15 {
            return Err("Invalid CPS2 audio ROM bank".into());
        }
        self.qsound.restore_runtime(state.qsound)?;
        self.main_audio_qsound_ram_write_count = state.main_audio_qsound_ram_write_count;
        self.last_main_audio_qsound_ram_write = state.last_main_audio_qsound_ram_write;
        self.secondary_qsound_ram_write_count = state.secondary_qsound_ram_write_count;
        self.last_secondary_qsound_ram_write = state.last_secondary_qsound_ram_write;
        self.rom_bank = state.rom_bank;
        *self.secondary_qsound_ram = state.secondary_qsound_ram;
        Ok(())
    }
}
impl Cps2AudioCpuExecutionProbe {
    pub(crate) fn save_runtime(&self) -> AudioState {
        AudioState {
            cpu: self.cpu.clone(),
            frame: self.frame,
            total_executed_t_states: self.total_executed_t_states,
            total_steps: self.total_steps,
            total_instructions: self.total_instructions,
            irq_t_state_phase: self.irq_t_state_phase,
            qsound_sample_phase_numerator: self.qsound_sample_phase_numerator,
            total_qsound_sample_frames: self.total_qsound_sample_frames,
            cycle_debt: self.cycle_debt,
            reset_asserted: self.reset_asserted,
            bus: self.bus.save_runtime(),
            fault_reason: Fault::capture(&self.fault_reason),
        }
    }
    pub(crate) fn restore_runtime(&mut self, state: AudioState) -> Result<(), String> {
        state.cpu.state().validate_runtime_state()?;
        if state.irq_t_state_phase >= CPS2_AUDIO_CPU_HZ
            || state.qsound_sample_phase_numerator >= CPS2_QSOUND_SAMPLE_PHASE_DENOMINATOR
            || state.cycle_debt > 64
            || state.frame == u64::MAX
            || state.total_executed_t_states
                > u64::MAX - u64::from(CPS2_AUDIO_CPU_MAX_T_STATES_PER_FRAME)
            || state.total_steps > u64::MAX - u64::from(CPS2_AUDIO_CPU_MAX_STEPS_PER_FRAME)
            || state.total_instructions > state.total_steps
            || state.total_qsound_sample_frames
                > u64::MAX - CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME as u64
        {
            return Err("Invalid CPS2 audio scheduler state".into());
        }
        self.bus.restore_runtime(state.bus)?;
        self.fault_reason = Fault::restore(state.fault_reason)?;
        self.cpu = state.cpu;
        self.frame = state.frame;
        self.total_executed_t_states = state.total_executed_t_states;
        self.total_steps = state.total_steps;
        self.total_instructions = state.total_instructions;
        self.irq_t_state_phase = state.irq_t_state_phase;
        self.qsound_sample_phase_numerator = state.qsound_sample_phase_numerator;
        self.total_qsound_sample_frames = state.total_qsound_sample_frames;
        self.cycle_debt = state.cycle_debt;
        self.reset_asserted = state.reset_asserted;
        Ok(())
    }
}
