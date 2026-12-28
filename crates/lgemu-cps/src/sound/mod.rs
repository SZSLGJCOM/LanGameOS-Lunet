mod msm6295;
#[cfg(test)]
mod research;
mod z80_memory;

use std::sync::Arc;

use lgemu_ym2151::speaker::{add_route, add_ym2151_route, clamp_speaker, ym2151_route_gain};
use lgemu_z80::{InterruptMode, Z80Cpu, Z80State};
use serde::{Deserialize, Serialize};
use z80_memory::{Z80Memory, Z80MemoryState};

#[cfg(test)]
use research::ResearchZ80Machine;
#[cfg(test)]
pub(crate) use research::{
    CpsResearchZ80AudioBankRecorder, CpsResearchZ80AudioBankSnapshot,
    CpsResearchZ80AudioBankWriteObservation, CpsResearchZ80BankedReadObservation,
};

pub(crate) use lgemu_ym2151::YM2151_CLOCK_HZ;
pub(crate) use msm6295::MSM6295_CLOCK_HZ;

#[cfg(test)]
use crate::cpu::{FRAME_RATE_DENOMINATOR, FRAME_RATE_NUMERATOR};

pub(crate) const Z80_CLOCK_HZ: u32 = 3_579_545;
/// MAME `cps1.cpp` `cps1_10MHz`: the mono speaker takes YM2151 outputs 0 and
/// 1 at 0.35 each and the OKI6295 at 0.30.
const CPS1_YM2151_ROUTE: f32 = 0.35;
const CPS1_OKI6295_ROUTE: f32 = 0.30;
#[cfg(test)]
pub(crate) const Z80_CYCLES_PER_FRAME: u32 =
    (Z80_CLOCK_HZ * FRAME_RATE_DENOMINATOR + FRAME_RATE_NUMERATOR / 2) / FRAME_RATE_NUMERATOR;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SoundMixEvidence {
    pub(crate) ym_nonzero_samples: usize,
    pub(crate) oki_nonzero_samples: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SoundStepEvidence {
    pub(crate) executed_cycles: u32,
    pub(crate) oki_active_voice_peak: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CpsSoundState {
    cpu: Z80State,
    cpu_cycles: u64,
    io: Z80MemoryState,
    sample_rate: u32,
    elapsed_cycles: u64,
}

pub(crate) struct CpsSound {
    cpu: Z80Cpu,
    cpu_cycles: u64,
    memory: Z80Memory,
    sample_rate: u32,
    elapsed_cycles: u64,
    frame_cycles: u64,
    frame_length: u64,
    /// Scratch for one frame of MSM6295 output before it is routed.
    oki_samples: Vec<f32>,
}

impl std::fmt::Debug for CpsSound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CpsSound")
            .field("sample_rate", &self.sample_rate)
            .field("pc", &self.pc())
            .finish()
    }
}

impl Clone for CpsSound {
    fn clone(&self) -> Self {
        Self {
            cpu: self.cpu.clone(),
            cpu_cycles: self.cpu_cycles,
            memory: self.memory.clone(),
            sample_rate: self.sample_rate,
            elapsed_cycles: self.elapsed_cycles,
            frame_cycles: self.frame_cycles,
            frame_length: self.frame_length,
            oki_samples: Vec::new(),
        }
    }
}

fn validate_cpu_state(state: &Z80State) -> Result<(), String> {
    state.validate_runtime_state()?;
    if state.maskable_interrupt_pending
        && state.iff1
        && state.interrupt_mode != InterruptMode::Mode1
    {
        return Err("CPS sound CPU state signals an unsupported interrupt mode".to_owned());
    }
    if state.non_maskable_interrupt_pending {
        return Err("CPS sound CPU state signals an unsupported NMI".to_owned());
    }
    Ok(())
}

impl CpsSound {
    pub(crate) fn from_roms(audio_rom: Arc<[u8]>, oki_rom: Arc<[u8]>, sample_rate: u32) -> Self {
        Self {
            cpu: Z80Cpu::new(),
            cpu_cycles: 0,
            memory: Z80Memory::new(audio_rom, oki_rom, sample_rate),
            sample_rate,
            elapsed_cycles: 0,
            frame_cycles: 0,
            frame_length: 0,
            oki_samples: Vec::new(),
        }
    }

    /// Starts a video frame of `sample_count` output samples that the Z80
    /// spans in `z80_cycles`, so YM2151 writes land at the sample matching
    /// the Z80's position in the frame.
    pub(crate) fn begin_frame(&mut self, sample_count: usize, z80_cycles: u64) {
        self.memory.ym_frame.begin(sample_count);
        self.frame_cycles = 0;
        self.frame_length = z80_cycles;
    }

    pub(crate) fn notify_sound_latch2(&mut self, value: u8) {
        self.memory.sound_latch2 = value;
        self.memory.sound_latch2_pending = true;
    }

    pub(crate) fn notify_sound_latch(&mut self, value: u8) {
        self.memory.sound_latch = value;
        self.memory.sound_latch_pending = true;
    }

    pub(crate) fn step_cycles_with_evidence(&mut self, cycles: u32) -> SoundStepEvidence {
        self.step_cycles_with_executor(cycles, |cpu, memory| {
            cpu.step(memory).map_or(0, |step| u32::from(step.t_states))
        })
    }

    /// Advances through the normal Z80 timing path while observing only local research facts.
    #[cfg(test)]
    pub(crate) fn step_cycles_with_research_z80_audio_bank_recorder(
        &mut self,
        cycles: u32,
        recorder: &mut CpsResearchZ80AudioBankRecorder,
    ) -> SoundStepEvidence {
        self.step_cycles_with_executor(cycles, |cpu, memory| {
            let previous_pc = cpu.state().pc;
            let used = {
                let mut machine = ResearchZ80Machine { memory, recorder };
                cpu.step(&mut machine)
                    .map_or(0, |step| u32::from(step.t_states))
            };
            recorder.record_bank_window_pc_transition(previous_pc, cpu.state().pc);
            used
        })
    }

    fn step_cycles_with_executor<F>(
        &mut self,
        cycles: u32,
        mut execute_instruction: F,
    ) -> SoundStepEvidence
    where
        F: FnMut(&mut Z80Cpu, &mut Z80Memory) -> u32,
    {
        let mut remaining = cycles;
        let mut executed = 0u32;
        let mut oki_active_voice_peak = self.active_oki_voice_count();
        while remaining > 0 {
            self.sync_ym_irq_line();
            let irq_deliverable =
                self.cpu.state().maskable_interrupt_pending && self.cpu.state().iff1;
            if self.cpu.state().halted && !irq_deliverable {
                let idle_cycles = self
                    .memory
                    .ym
                    .cycles_until_timer_event()
                    .unwrap_or(remaining)
                    .min(remaining)
                    .max(1);
                self.memory.advance_cycles(idle_cycles);
                oki_active_voice_peak = oki_active_voice_peak.max(self.active_oki_voice_count());
                executed = executed.saturating_add(idle_cycles);
                remaining -= idle_cycles;
                continue;
            }
            self.memory
                .ym_frame
                .set_cpu_time(self.frame_cycles + u64::from(executed), self.frame_length);
            let used = execute_instruction(&mut self.cpu, &mut self.memory);
            if used == 0 {
                break;
            }
            self.cpu_cycles = self.cpu_cycles.saturating_add(u64::from(used));
            self.memory.advance_cycles(used);
            oki_active_voice_peak = oki_active_voice_peak.max(self.active_oki_voice_count());
            executed = executed.saturating_add(used);
            remaining = remaining.saturating_sub(used);
        }
        self.sync_ym_irq_line();
        self.frame_cycles += u64::from(executed);
        self.elapsed_cycles = self.elapsed_cycles.saturating_add(u64::from(executed));
        SoundStepEvidence {
            executed_cycles: executed,
            oki_active_voice_peak,
        }
    }

    #[cfg(test)]
    pub(crate) fn step_cycles(&mut self, cycles: u32) -> u32 {
        self.step_cycles_with_evidence(cycles).executed_cycles
    }

    fn sync_ym_irq_line(&mut self) {
        let state = self.cpu.state_mut();
        state.maskable_interrupt_pending = self.memory.ym.irq_active()
            && state.iff1
            && state.interrupt_mode == InterruptMode::Mode1;
    }

    /// Writes the frame begun by [`Self::begin_frame`] as the MAME speaker:
    /// the YM2151 (rendered in step with the Z80's register writes) and the
    /// MSM6295 at their `cps1.cpp` routes, clamped at the output.
    pub(crate) fn write_samples(&mut self, output: &mut Vec<f32>) -> SoundMixEvidence {
        let ym = self.memory.ym_frame.finish(&mut self.memory.ym);
        self.oki_samples.resize(ym.len(), 0.0);
        let oki_nonzero_samples = self.memory.oki.write_samples(&mut self.oki_samples);
        output.clear();
        output.resize(ym.len(), 0.0);
        let ym_nonzero_samples = add_ym2151_route(output, ym, ym2151_route_gain(CPS1_YM2151_ROUTE));
        add_route(output, &self.oki_samples, CPS1_OKI6295_ROUTE);
        clamp_speaker(output);
        SoundMixEvidence {
            ym_nonzero_samples,
            oki_nonzero_samples,
        }
    }

    #[cfg(test)]
    fn generate_samples(&mut self, count: usize) -> Vec<f32> {
        let mut output = Vec::with_capacity(count);
        self.begin_frame(count, 0);
        let _ = self.write_samples(&mut output);
        output
    }

    pub(crate) fn pc(&self) -> u16 {
        self.cpu.state().pc
    }

    pub(crate) fn sound_latch_consumptions(&self) -> (u64, u64) {
        (
            self.memory.sound_latch_consumptions,
            self.memory.sound_latch2_consumptions,
        )
    }

    pub(crate) fn ym_irq_assertion_count(&self) -> u64 {
        self.memory.ym.irq_assertion_count()
    }

    pub(crate) fn active_oki_voice_count(&self) -> usize {
        self.memory.oki.active_voice_count()
    }

    #[cfg(test)]
    pub(crate) fn cycle_count_for_test(&self) -> u64 {
        self.elapsed_cycles
    }

    pub(crate) fn export_state(&self) -> CpsSoundState {
        CpsSoundState {
            cpu: self.cpu.state().clone(),
            cpu_cycles: self.cpu_cycles,
            io: self.memory.export_state(),
            sample_rate: self.sample_rate,
            elapsed_cycles: self.elapsed_cycles,
        }
    }

    #[cfg(test)]
    pub(crate) fn export_state_into(&self, state: &mut CpsSoundState) {
        state.cpu = self.cpu.state().clone();
        state.cpu_cycles = self.cpu_cycles;
        self.memory.export_state_into(&mut state.io);
        state.sample_rate = self.sample_rate;
        state.elapsed_cycles = self.elapsed_cycles;
    }

    pub(crate) fn validate_state(&self, state: &CpsSoundState) -> Result<(), String> {
        if state.sample_rate == 0 || state.sample_rate != self.sample_rate {
            return Err(format!(
                "CPS sound state sample rate {} does not match runtime {}",
                state.sample_rate, self.sample_rate
            ));
        }
        validate_cpu_state(&state.cpu)?;
        if state.elapsed_cycles < state.cpu_cycles {
            return Err("CPS sound elapsed cycles precede the Z80 execution counter".to_string());
        }
        self.memory.validate_state(&state.io)?;
        self.memory
            .oki
            .validate_elapsed_cycles(&state.io.oki, state.elapsed_cycles)?;
        Ok(())
    }

    pub(crate) fn import_state(&mut self, state: &CpsSoundState) -> Result<(), String> {
        self.validate_state(state)?;
        let mut memory = self.memory.clone();
        memory.import_state(&state.io)?;

        self.cpu = Z80Cpu::from_state(state.cpu.clone());
        self.cpu_cycles = state.cpu_cycles;
        self.memory = memory;
        self.sample_rate = state.sample_rate;
        self.elapsed_cycles = state.elapsed_cycles;
        Ok(())
    }
}

#[cfg(test)]
impl CpsSoundState {
    pub(crate) fn buffer_identity(&self) -> [usize; 1] {
        [self.io.work_ram.as_ptr().addr()]
    }
}

#[cfg(test)]
mod mix_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod ym_stereo_tests;
#[cfg(test)]
mod ym_tests;
