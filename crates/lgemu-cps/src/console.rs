use crate::boot_probe::{
    BootProbeRecorder, BootProbeSnapshot, CpsBootProbe, SoundProbeSnapshot, build_probe,
};
#[cfg(test)]
use crate::bus::CpsResearchVideoTraceSnapshot;
use crate::bus::{CpsBResearchOverlay, CpsBus, CpsBusRuntime};
use crate::cartridge::CpsCartridge;
#[cfg(test)]
use crate::cpu::CPU_CYCLES_PER_FRAME;
#[cfg(test)]
use crate::cpu::CpsResearchCpuExceptionRecorder;
use crate::cpu::{
    CPU_CLOCK_HZ, Cpu68000, Cpu68000State, FRAME_RATE_DENOMINATOR, FRAME_RATE_NUMERATOR,
    FRAME_SLICES, PIXEL_CLOCK_HZ, TOTAL_SCANLINES, VBLANK_START_SCANLINE, m68k_cycles_per_scanline,
    main_cpu_clock_is_supported,
};
#[cfg(test)]
use crate::gfx::{
    CpsResearch1941DirectCodeRenderSnapshot, CpsResearch1941PixelLayout,
    CpsResearchVideoDecodeSnapshot,
};
use crate::gfx::{FRAME_HEIGHT, FRAME_WIDTH};
use crate::input::CpsFrameInput;
#[cfg(test)]
use crate::research::cps1_1941::Cps1ResearchRuntimeProbeCartridge;
use crate::romdb::{
    CpsAudioBoardProfile, CpsDisplayRotation, CpsEepromProfile, CpsOptionalPeripheralProfile,
    CpsRuntimeProfile, runtime_profile_for_layout,
};
#[cfg(test)]
use crate::sound::CpsResearchZ80AudioBankRecorder;
use crate::sound::{
    CpsSound, CpsSoundState, MSM6295_CLOCK_HZ, SoundStepEvidence, YM2151_CLOCK_HZ, Z80_CLOCK_HZ,
};
use langameos_codec::ArtifactFormat;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;

pub const FRAME_BUFFER_LEN: usize = FRAME_WIDTH * FRAME_HEIGHT * 4;
const SAVE_STATE_PAYLOAD_LIMIT: usize = 128 * 1024 * 1024;
const SAVE_STATE_ARTIFACT_FORMAT: ArtifactFormat =
    ArtifactFormat::new(*b"LGCPSV11", 11, SAVE_STATE_PAYLOAD_LIMIT);
const AUDIO_SAMPLE_RATE: u32 = 44_100;
const MAX_AUDIO_SAMPLES_PER_FRAME: usize = 740;
const MAX_Z80_CYCLE_DEBT: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpsFrameSummary {
    pub frame: u64,
    pub cpu_cycles: u64,
    pub sound_sample_count: usize,
    pub ym_nonzero_samples: usize,
    pub oki_nonzero_samples: usize,
    pub oki_active_voice_peak: usize,
    pub oki_active_voice_now: usize,
}

#[derive(Debug, Clone)]
pub struct CpsConsole {
    cpu: Cpu68000,
    cartridge_digest: [u8; 32],
    runtime_profile: CpsRuntimeProfile,
    frame: u64,
    cpu_cycles: u64,
    m68k_cycle_debt: u32,
    z80_cycle_debt: u32,
    z80_cycle_remainder: u32,
    audio_sample_remainder: u32,
    framebuffer: Vec<u8>,
    audio_samples: Vec<f32>,
    audio_synth: AudioSynth,
    z80_sound: CpsSound,
    last_input: CpsFrameInput,
    boot_probe_recorder: BootProbeRecorder,
}

impl CpsConsole {
    pub fn from_zip(path: &Path) -> Result<Self, String> {
        let cartridge = CpsCartridge::from_zip(path)?;
        Self::from_cartridge(cartridge)
    }

    pub fn from_rom_path(path: &Path) -> Result<Self, String> {
        let cartridge = CpsCartridge::from_rom_path(path)?;
        Self::from_cartridge(cartridge)
    }

    pub fn from_cartridge(cartridge: impl Into<Arc<CpsCartridge>>) -> Result<Self, String> {
        let cartridge = cartridge.into();
        Self::from_cartridge_and_bus(Arc::clone(&cartridge), CpsBus::new(cartridge))
    }

    fn from_cartridge_and_bus(cartridge: Arc<CpsCartridge>, bus: CpsBus) -> Result<Self, String> {
        let runtime_profile = runtime_profile_for_layout(cartridge.layout_id.as_deref());
        if cartridge.layout_id.is_some() {
            validate_registered_runtime_profile(runtime_profile)?;
        }
        let cartridge_digest = cartridge.identity_digest();
        let mut cpu = Cpu68000::new(bus);
        cpu.reset(cartridge.as_ref());
        let z80_sound = CpsSound::from_roms(
            Arc::clone(&cartridge.z80_rom),
            Arc::clone(&cartridge.oki_rom),
            AUDIO_SAMPLE_RATE,
        );
        Ok(Self {
            cpu,
            cartridge_digest,
            runtime_profile,
            frame: 0,
            cpu_cycles: 0,
            m68k_cycle_debt: 0,
            z80_cycle_debt: 0,
            z80_cycle_remainder: 0,
            audio_sample_remainder: 0,
            framebuffer: vec![0; FRAME_BUFFER_LEN],
            audio_samples: Vec::with_capacity(MAX_AUDIO_SAMPLES_PER_FRAME),
            audio_synth: AudioSynth::new(AUDIO_SAMPLE_RATE),
            z80_sound,
            last_input: CpsFrameInput::default(),
            boot_probe_recorder: BootProbeRecorder::default(),
        })
    }

    /// Builds the test-only CPS runtime used by the closed 1941 local research probe.
    ///
    /// The local-media probe's capability is created from a byte-verified research assembly;
    /// crate-local unit tests may opt into its fixed synthetic fixture. Registered product
    /// cartridges and arbitrary media/configuration values cannot select this overlay.
    #[cfg(test)]
    pub(crate) fn from_cps1_1941_research_runtime_probe(
        cartridge: Cps1ResearchRuntimeProbeCartridge,
    ) -> Result<Self, String> {
        let bus = CpsBus::new_cps1_1941_research_runtime_probe(&cartridge);
        Self::from_cartridge_and_bus(cartridge.cartridge(), bus)
    }

    pub fn boot_probe(&self) -> CpsBootProbe {
        let cart = self.cpu.bus().cartridge();
        let mmio = self.cpu.bus().mmio_probe_snapshot();
        let (sound_latch_consumptions, sound_latch2_consumptions) =
            self.z80_sound.sound_latch_consumptions();
        let mut probe = build_probe(BootProbeSnapshot {
            recorder: &self.boot_probe_recorder,
            mmio: &mmio,
            layout_id: cart.layout_id.as_deref(),
            board: cart.board.as_deref(),
            frame: self.frame,
            pc: self.cpu.pc(),
            vram_nonzero_bytes: self.vram_nonzero_bytes(),
            z80_pc: self.z80_sound.pc(),
            sound: SoundProbeSnapshot {
                sound_latch_consumptions,
                sound_latch2_consumptions,
                ym_irq_assertions: self.z80_sound.ym_irq_assertion_count(),
                oki_active_voices: self.z80_sound.active_oki_voice_count(),
            },
            framebuffer: &self.framebuffer,
        });
        probe.layer_enable = self.cpu.bus().gfx().layer_enable();
        probe.layer_enable_writes = self.cpu.bus().gfx().layer_enable_writes();
        probe
    }

    pub fn game_title(&self) -> &str {
        &self.cpu.bus().cartridge().game_title
    }

    pub fn layout_id(&self) -> Option<&str> {
        self.cpu.bus().cartridge().layout_id.as_deref()
    }

    pub fn board(&self) -> Option<&str> {
        self.cpu.bus().cartridge().board.as_deref()
    }

    /// Returns the layout-owned presentation orientation for the raw CPS frame.
    ///
    /// The emulator framebuffer remains in the board's native scanout geometry;
    /// the presenter applies this metadata without changing deterministic core
    /// pixels, frame hashes, or the static CPS video descriptor.
    pub fn display_rotation(&self) -> CpsDisplayRotation {
        self.runtime_profile.display_rotation
    }

    /// Returns the exact registered layout profile selected at construction time.
    ///
    /// Developer cartridges without a registered layout return the conservative unverified
    /// profile and remain outside product admission.
    pub const fn runtime_profile(&self) -> CpsRuntimeProfile {
        self.runtime_profile
    }

    pub fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }

    pub fn cpu_cycles(&self) -> u64 {
        self.cpu_cycles
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    pub fn cpu(&self) -> &Cpu68000 {
        &self.cpu
    }

    /// Guest MMIO reads observed by this core, distinct from merely setting host input.
    pub fn input_read_counts(&self) -> [u64; 3] {
        self.cpu.bus().input_read_counts()
    }

    #[cfg(test)]
    pub(crate) fn research_video_decode_snapshot(&self) -> CpsResearchVideoDecodeSnapshot {
        self.cpu.bus().research_video_decode_snapshot()
    }

    #[cfg(test)]
    pub(crate) fn render_research_1941_pixel_layout_candidate(
        &self,
        framebuffer: &mut [u8],
        pixel_layout: CpsResearch1941PixelLayout,
    ) -> CpsResearch1941DirectCodeRenderSnapshot {
        self.cpu
            .bus()
            .render_research_1941_pixel_layout_candidate(framebuffer, pixel_layout)
    }

    #[cfg(test)]
    pub(crate) fn render_research_1941_pixel_layout_candidate_with_layer_mask(
        &self,
        framebuffer: &mut [u8],
        pixel_layout: CpsResearch1941PixelLayout,
        layer_mask: u8,
    ) -> CpsResearch1941DirectCodeRenderSnapshot {
        self.cpu
            .bus()
            .render_research_1941_pixel_layout_candidate_with_layer_mask(
                framebuffer,
                pixel_layout,
                layer_mask,
            )
    }

    #[cfg(test)]
    pub(crate) fn render_research_1941_tile_sheet(
        &self,
        framebuffer: &mut [u8],
        pixel_layout: CpsResearch1941PixelLayout,
        tile_size: usize,
        first_code: usize,
    ) {
        self.cpu.bus().render_research_1941_tile_sheet(
            framebuffer,
            pixel_layout,
            tile_size,
            first_code,
        );
    }

    #[cfg(test)]
    pub(crate) fn begin_research_video_trace(&mut self) {
        self.cpu.bus_mut().begin_research_video_trace();
    }

    #[cfg(test)]
    pub(crate) fn take_research_video_trace(&mut self) -> Option<CpsResearchVideoTraceSnapshot> {
        self.cpu.bus_mut().take_research_video_trace()
    }

    pub fn vram_nonzero_bytes(&self) -> u64 {
        self.cpu.bus().vram_nonzero_bytes()
    }

    pub fn drain_audio_samples(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.audio_samples)
    }

    pub fn save_state(&self) -> Result<Vec<u8>, String> {
        let state = CpsSaveState {
            cartridge_digest: self.cartridge_digest,
            machine: self.capture_machine_state(),
            boot_probe_recorder: self.boot_probe_recorder.clone(),
        };
        encode_save_state(&state)
    }

    pub fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        let state: CpsSaveState = decode_save_state(data)?;
        if state.cartridge_digest != self.cartridge_digest {
            return Err("CPS save state belongs to a different cartridge".to_string());
        }
        state.boot_probe_recorder.validate()?;
        self.restore_machine_state(state.machine)?;
        self.boot_probe_recorder = state.boot_probe_recorder;
        self.audio_samples.clear();
        self.framebuffer.fill(0);
        Ok(())
    }

    /// Persistent B-board 93C46 cell image (128 big-endian bytes on Pang! 3).
    /// `None` when the loaded set has no board EEPROM.
    pub fn export_nvram(&self) -> Option<Vec<u8>> {
        self.cpu.bus().export_nvram()
    }

    /// Restores a previously exported 93C46 cell image onto this console.
    pub fn import_nvram(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.cpu.bus_mut().import_nvram(bytes)
    }

    /// Current cabinet DIP switch bytes (DSWA / DSWB / DSWC).
    pub fn dip_switches(&self) -> [u8; 3] {
        self.cpu.bus().dip_switches()
    }

    /// Replaces the cabinet DIP switch bytes observed on the 68000 DIP ports.
    pub fn set_dip_switches(&mut self, switches: [u8; 3]) {
        self.cpu.bus_mut().set_dip_switches(switches);
    }

    fn capture_machine_state(&self) -> CpsMachineState {
        CpsMachineState {
            frame: self.frame,
            cpu_cycles: self.cpu_cycles,
            m68k_cycle_debt: self.m68k_cycle_debt,
            z80_cycle_debt: self.z80_cycle_debt,
            z80_cycle_remainder: self.z80_cycle_remainder,
            audio_sample_remainder: self.audio_sample_remainder,
            cpu_state: self.cpu.export_state(),
            bus_runtime: self.cpu.bus().runtime_snapshot(),
            z80_sound: self.z80_sound.export_state(),
            last_input: self.last_input,
            audio_synth: self.audio_synth.clone(),
            cps_b_research_overlay: self.cpu.bus().cps_b_research_overlay(),
        }
    }

    fn validate_machine_state(&self, state: &CpsMachineState) -> Result<(), String> {
        state.validate_timing(self.m68k_cycles_per_frame())?;
        state.bus_runtime.validate_dimensions()?;
        self.cpu
            .bus()
            .validate_cps_b_research_overlay(state.cps_b_research_overlay)?;
        self.cpu
            .bus()
            .validate_runtime_profile(&state.bus_runtime)?;
        state.cpu_state.validate()?;
        self.z80_sound.validate_state(&state.z80_sound)?;
        state
            .audio_synth
            .validate_sample_rate(self.audio_synth.sample_rate)
    }

    fn restore_machine_state(&mut self, state: CpsMachineState) -> Result<(), String> {
        self.validate_machine_state(&state)?;
        self.cpu.import_state(&state.cpu_state)?;
        self.z80_sound.import_state(&state.z80_sound)?;
        self.cpu.bus_mut().restore_runtime(state.bus_runtime);
        self.frame = state.frame;
        self.cpu_cycles = state.cpu_cycles;
        self.m68k_cycle_debt = state.m68k_cycle_debt;
        self.z80_cycle_debt = state.z80_cycle_debt;
        self.z80_cycle_remainder = state.z80_cycle_remainder;
        self.audio_sample_remainder = state.audio_sample_remainder;
        self.last_input = state.last_input;
        self.audio_synth = state.audio_synth;
        Ok(())
    }

    pub fn run_frame(&mut self, input: CpsFrameInput) -> Result<CpsFrameSummary, String> {
        self.validate_frame_advance()?;
        Ok(self.run_frame_infallible(input, true))
    }

    pub fn run_soak_frame(&mut self, input: CpsFrameInput) -> Result<CpsFrameSummary, String> {
        self.validate_frame_advance()?;
        Ok(self.run_frame_infallible(input, false))
    }

    /// 68000 cycles per scanline for this console's registered main clock.
    fn m68k_cycles_per_scanline(&self) -> u32 {
        let hz = self.runtime_profile.clocks.main_cpu_hz;
        if main_cpu_clock_is_supported(hz) {
            m68k_cycles_per_scanline(hz)
        } else {
            m68k_cycles_per_scanline(CPU_CLOCK_HZ)
        }
    }

    /// 68000 cycles per 262-line frame for this console's registered main clock.
    fn m68k_cycles_per_frame(&self) -> u32 {
        self.m68k_cycles_per_scanline() * TOTAL_SCANLINES
    }

    pub(crate) fn validate_frame_advance(&self) -> Result<(), String> {
        self.frame
            .checked_add(1)
            .ok_or_else(|| "CPS frame counter overflow".to_string())?;
        self.cpu_cycles
            .checked_add(u64::from(self.m68k_cycles_per_frame()))
            .ok_or_else(|| "CPS CPU cycle counter overflow".to_string())?;
        Ok(())
    }

    pub(crate) fn run_frame_infallible(
        &mut self,
        input: CpsFrameInput,
        render_frame: bool,
    ) -> CpsFrameSummary {
        self.run_frame_with_executors(
            input,
            render_frame,
            |cpu, budget| cpu.execute(budget),
            |sound, cycles| sound.step_cycles_with_evidence(cycles),
        )
    }

    /// Advances a full rendered frame through the normal CPS timing path while recording only
    /// local research facts from the 68000 and existing Z80 memory callback surface.
    #[cfg(test)]
    pub(crate) fn run_research_frame_with_recorders(
        &mut self,
        input: CpsFrameInput,
        exception_recorder: &mut CpsResearchCpuExceptionRecorder,
        z80_audio_bank_recorder: &mut CpsResearchZ80AudioBankRecorder,
    ) -> Result<CpsFrameSummary, String> {
        self.validate_frame_advance()?;
        self.cpu
            .bus_mut()
            .set_research_video_trace_frame(self.frame.saturating_add(1));
        Ok(self.run_frame_with_executors(
            input,
            true,
            |cpu, budget| cpu.execute_with_research_exception_recorder(budget, exception_recorder),
            |sound, cycles| {
                sound.step_cycles_with_research_z80_audio_bank_recorder(
                    cycles,
                    z80_audio_bank_recorder,
                )
            },
        ))
    }

    fn run_frame_with_executors<F, G>(
        &mut self,
        input: CpsFrameInput,
        render_frame: bool,
        mut execute_m68k: F,
        mut execute_z80: G,
    ) -> CpsFrameSummary
    where
        F: FnMut(&mut Cpu68000, i32) -> u32,
        G: FnMut(&mut CpsSound, u32) -> SoundStepEvidence,
    {
        let input = input.for_profile(self.runtime_profile.input);
        self.detect_triggers(&input);
        self.last_input = input;
        self.cpu.bus_mut().input_mut().set_frame_input(input);

        let cycles_per_scanline = self.m68k_cycles_per_scanline();
        let cycles_per_frame = self.m68k_cycles_per_frame();
        let m68k_slice = cycles_per_frame / FRAME_SLICES;
        let z80_frame_cycles = next_frame_units(Z80_CLOCK_HZ, &mut self.z80_cycle_remainder);
        let samples_count =
            next_frame_units(AUDIO_SAMPLE_RATE, &mut self.audio_sample_remainder) as usize;
        self.z80_sound.begin_frame(
            samples_count,
            u64::from(z80_frame_cycles.saturating_sub(self.z80_cycle_debt)),
        );
        let mut cycles_this_frame = self.m68k_cycle_debt;
        let mut next_scanline: u32 = 0;
        let mut completed_sound_slices: u32 = 0;
        let mut oki_active_voice_peak = self.z80_sound.active_oki_voice_count();

        self.process_raster_scanline(next_scanline, render_frame);
        next_scanline = next_scanline.saturating_add(1);

        while cycles_this_frame < cycles_per_frame {
            let next_raster_boundary = next_scanline
                .saturating_mul(cycles_per_scanline)
                .min(cycles_per_frame);
            let next_sound_boundary = (completed_sound_slices + 1)
                .saturating_mul(m68k_slice)
                .min(cycles_per_frame);
            let execution_end = next_raster_boundary.min(next_sound_boundary);
            let budget = execution_end.saturating_sub(cycles_this_frame) as i32;
            let used = execute_m68k(&mut self.cpu, budget);
            if used == 0 {
                cycles_this_frame = execution_end;
            } else {
                cycles_this_frame = cycles_this_frame.saturating_add(used);
            }

            while next_scanline < TOTAL_SCANLINES
                && cycles_this_frame >= next_scanline.saturating_mul(cycles_per_scanline)
            {
                self.process_raster_scanline(next_scanline, render_frame);
                next_scanline = next_scanline.saturating_add(1);
            }

            while completed_sound_slices < FRAME_SLICES
                && cycles_this_frame >= (completed_sound_slices + 1).saturating_mul(m68k_slice)
            {
                if let Some(latch) = self.cpu.bus_mut().take_sound_latch() {
                    self.boot_probe_recorder.record_sound_latch();
                    self.z80_sound.notify_sound_latch(latch);
                }
                if let Some(latch) = self.cpu.bus_mut().take_sound_latch2() {
                    self.boot_probe_recorder.record_sound_latch2();
                    self.z80_sound.notify_sound_latch2(latch);
                }

                let z80_slice_start =
                    completed_sound_slices.saturating_mul(z80_frame_cycles) / FRAME_SLICES;
                let z80_slice_end =
                    (completed_sound_slices + 1).saturating_mul(z80_frame_cycles) / FRAME_SLICES;
                let z80_slice_budget = z80_slice_end.saturating_sub(z80_slice_start);
                let carried_cycles = self.z80_cycle_debt.min(z80_slice_budget);
                self.z80_cycle_debt -= carried_cycles;
                let executable_cycles = z80_slice_budget - carried_cycles;
                let sound_step = execute_z80(&mut self.z80_sound, executable_cycles);
                let executed_cycles = sound_step.executed_cycles;
                oki_active_voice_peak = oki_active_voice_peak.max(sound_step.oki_active_voice_peak);
                self.z80_cycle_debt = self
                    .z80_cycle_debt
                    .saturating_add(executed_cycles.saturating_sub(executable_cycles));
                completed_sound_slices = completed_sound_slices.saturating_add(1);
            }
        }

        while next_scanline < TOTAL_SCANLINES {
            self.process_raster_scanline(next_scanline, render_frame);
            next_scanline = next_scanline.saturating_add(1);
        }
        self.m68k_cycle_debt = cycles_this_frame.saturating_sub(cycles_per_frame);

        self.frame += 1;
        self.cpu_cycles += u64::from(cycles_per_frame);

        let sound_evidence = self.z80_sound.write_samples(&mut self.audio_samples);
        let oki_active_voice_now = self.z80_sound.active_oki_voice_count();
        if self.uses_synth_fallback() {
            self.audio_synth.mix_samples(&mut self.audio_samples);
        }

        if render_frame {
            #[cfg(feature = "debug-hud")]
            self.draw_status_hud(input);
        }

        self.boot_probe_recorder.observe_pc(self.cpu.pc());

        CpsFrameSummary {
            frame: self.frame,
            cpu_cycles: self.cpu_cycles,
            sound_sample_count: samples_count,
            ym_nonzero_samples: sound_evidence.ym_nonzero_samples,
            oki_nonzero_samples: sound_evidence.oki_nonzero_samples,
            oki_active_voice_peak,
            oki_active_voice_now,
        }
    }

    fn process_raster_scanline(&mut self, scanline: u32, render_frame: bool) {
        if scanline == 16 {
            self.cpu.bus_mut().set_vblank(false);
        }
        if scanline == VBLANK_START_SCANLINE {
            self.enter_vblank(render_frame);
        }
    }

    fn enter_vblank(&mut self, render_frame: bool) {
        // Standard CPS-1 boards present a complete stable frame at vblank, before copying live
        // object RAM into the one-frame-delayed OBJ buffer.  1941's B-05/YI24B configuration has
        // no verified partial/raster display path, so it must not sample the guest's in-progress
        // VRAM writes one scanline at a time.
        if render_frame {
            self.cpu
                .bus_mut()
                .finish_video_frame(Some(&mut self.framebuffer));
        } else {
            self.cpu.bus_mut().finish_video_frame(None);
        }
        self.cpu.bus_mut().set_vblank(true);
        self.cpu.request_vblank_irq();
    }

    fn uses_synth_fallback(&self) -> bool {
        self.cpu.bus().cartridge().uses_synth_fallback()
    }

    fn detect_triggers(&mut self, current: &CpsFrameInput) {
        if !self.uses_synth_fallback() {
            return;
        }
        if current.player1.coin && !self.last_input.player1.coin {
            self.audio_synth.trigger_coin();
        }
        if current.player2.coin && !self.last_input.player2.coin {
            self.audio_synth.trigger_coin();
        }

        let frequencies = [
            (current.player1.lp, 261.63),
            (current.player1.mp, 329.63),
            (current.player1.hp, 392.00),
            (current.player1.lk, 440.00),
            (current.player1.mk, 523.25),
            (current.player1.hk, 659.25),
        ];
        for &(pressed, freq) in &frequencies {
            if pressed {
                self.audio_synth.trigger_action(freq);
                break;
            }
        }
    }

    #[cfg(feature = "debug-hud")]
    fn draw_status_hud(&mut self, input: CpsFrameInput) {
        draw_rect(&mut self.framebuffer, 8, 8, 368, 34, [20, 20, 36]);
        draw_string(
            &mut self.framebuffer,
            12,
            14,
            "CAPCOM PLAY SYSTEM",
            255,
            220,
            100,
        );
        let title = format!(
            "{} PC={:06X}",
            truncate_title(self.game_title(), 14),
            self.cpu.pc()
        );
        draw_string(&mut self.framebuffer, 12, 24, &title, 220, 220, 220);

        draw_string(&mut self.framebuffer, 12, 200, "1P", 255, 255, 255);
        draw_button_state(&mut self.framebuffer, 28, 200, "LP", input.player1.lp);
        draw_button_state(&mut self.framebuffer, 48, 200, "MP", input.player1.mp);
        draw_button_state(&mut self.framebuffer, 68, 200, "HP", input.player1.hp);
        draw_button_state(&mut self.framebuffer, 88, 200, "COIN", input.player1.coin);
        draw_button_state(
            &mut self.framebuffer,
            118,
            200,
            "START",
            input.player1.start,
        );
    }
}

fn validate_registered_runtime_profile(profile: CpsRuntimeProfile) -> Result<(), String> {
    for (domain, declared, implemented) in [
        (
            "main CPU",
            u64::from(profile.clocks.main_cpu_hz),
            if main_cpu_clock_is_supported(profile.clocks.main_cpu_hz) {
                u64::from(profile.clocks.main_cpu_hz)
            } else {
                u64::from(CPU_CLOCK_HZ)
            },
        ),
        (
            "pixel",
            u64::from(profile.clocks.pixel_hz),
            u64::from(PIXEL_CLOCK_HZ),
        ),
        (
            "audio CPU",
            u64::from(profile.clocks.audio_cpu_hz),
            u64::from(Z80_CLOCK_HZ),
        ),
        (
            "YM2151",
            u64::from(profile.clocks.ym2151_hz),
            u64::from(YM2151_CLOCK_HZ),
        ),
        (
            "MSM6295 oscillator",
            u64::from(profile.clocks.msm6295_hz),
            MSM6295_CLOCK_HZ,
        ),
    ] {
        if declared != implemented {
            return Err(format!(
                "CPS-1 registered {domain} clock {declared} Hz is unsupported; current runtime implements {implemented} Hz"
            ));
        }
    }

    if !profile.input.is_supported_by_current_core() {
        return Err("CPS-1 registered input profile is unsupported by the current runtime".into());
    }
    if !matches!(profile.audio_board, CpsAudioBoardProfile::Ym2151Msm6295) {
        return Err("CPS-1 registered audio-board profile is unsupported".into());
    }
    if !matches!(
        profile.eeprom,
        CpsEepromProfile::NotPresent | CpsEepromProfile::Eeprom93C46SixteenBitOnCpsB
    ) {
        return Err("CPS-1 registered EEPROM behavior is unverified or unsupported".into());
    }
    if !profile.video.has_compatible_protection(profile.protection) {
        return Err("CPS-1 registered protection profile does not match its video board".into());
    }
    if !matches!(
        profile.optional_peripherals,
        CpsOptionalPeripheralProfile::None
    ) {
        return Err("CPS-1 registered optional peripherals are unverified or unsupported".into());
    }

    debug_assert!(profile.is_supported_by_current_core());
    Ok(())
}

#[cfg(feature = "debug-hud")]
fn truncate_title(title: &str, max_chars: usize) -> String {
    let chars: Vec<char> = title.chars().collect();
    if chars.len() <= max_chars {
        title.to_uppercase()
    } else {
        chars[..max_chars].iter().collect::<String>().to_uppercase()
    }
}

#[cfg(feature = "debug-hud")]
fn draw_rect(fb: &mut [u8], x: usize, y: usize, w: usize, h: usize, color: [u8; 3]) {
    for row in 0..h {
        let py = y + row;
        if py >= FRAME_HEIGHT {
            continue;
        }
        for col in 0..w {
            let px = x + col;
            if px >= FRAME_WIDTH {
                continue;
            }
            let offset = (py * FRAME_WIDTH + px) * 4;
            fb[offset..offset + 3].copy_from_slice(&color);
            fb[offset + 3] = 255;
        }
    }
}

#[cfg(feature = "debug-hud")]
fn draw_button_state(fb: &mut [u8], x: usize, y: usize, label: &str, pressed: bool) {
    let (r, g, b) = if pressed {
        (50, 220, 100)
    } else {
        (100, 100, 100)
    };
    draw_string(fb, x, y, label, r, g, b);
}

#[cfg(feature = "debug-hud")]
fn draw_string(fb: &mut [u8], x: usize, y: usize, s: &str, r: u8, g: u8, b: u8) {
    let mut current_x = x;
    for c in s.chars() {
        if c == ' ' {
            current_x += 6;
            continue;
        }
        draw_char(fb, current_x, y, c, r, g, b);
        current_x += 6;
    }
}

#[cfg(feature = "debug-hud")]
fn draw_char(fb: &mut [u8], x: usize, y: usize, c: char, r: u8, g: u8, b: u8) {
    let cols = get_char_cols(c);
    for (col_idx, col_byte) in cols.into_iter().enumerate() {
        let px = x + col_idx;
        if px >= FRAME_WIDTH {
            continue;
        }
        for row_idx in 0..8 {
            let py = y + row_idx;
            if py >= FRAME_HEIGHT {
                continue;
            }
            if (col_byte >> row_idx) & 1 != 0 {
                let offset = (py * FRAME_WIDTH + px) * 4;
                fb[offset] = r;
                fb[offset + 1] = g;
                fb[offset + 2] = b;
                fb[offset + 3] = 255;
            }
        }
    }
}

#[cfg(feature = "debug-hud")]
fn get_char_cols(c: char) -> [u8; 5] {
    match c.to_ascii_uppercase() {
        'A' => [0x7C, 0x12, 0x12, 0x12, 0x7C],
        'B' => [0x7E, 0x4A, 0x4A, 0x4A, 0x34],
        'C' => [0x3C, 0x42, 0x42, 0x42, 0x24],
        'D' => [0x7E, 0x42, 0x42, 0x24, 0x18],
        'E' => [0x7E, 0x4A, 0x4A, 0x4A, 0x42],
        'F' => [0x7E, 0x0A, 0x0A, 0x0A, 0x02],
        'G' => [0x3C, 0x42, 0x4A, 0x4A, 0x3A],
        'H' => [0x7E, 0x08, 0x08, 0x08, 0x7E],
        'I' => [0x42, 0x42, 0x7E, 0x42, 0x42],
        'J' => [0x20, 0x40, 0x42, 0x3E, 0x02],
        'K' => [0x7E, 0x08, 0x14, 0x22, 0x44],
        'L' => [0x7E, 0x40, 0x40, 0x40, 0x40],
        'M' => [0x7E, 0x02, 0x0C, 0x02, 0x7E],
        'N' => [0x7E, 0x04, 0x08, 0x10, 0x7E],
        'O' => [0x3C, 0x42, 0x42, 0x42, 0x3C],
        'P' => [0x7E, 0x12, 0x12, 0x12, 0x0C],
        'Q' => [0x3C, 0x42, 0x52, 0x22, 0x5C],
        'R' => [0x7E, 0x12, 0x22, 0x42, 0x0C],
        'S' => [0x24, 0x4A, 0x4A, 0x4A, 0x30],
        'T' => [0x02, 0x02, 0x7E, 0x02, 0x02],
        'U' => [0x3E, 0x40, 0x40, 0x40, 0x3E],
        'V' => [0x1E, 0x20, 0x40, 0x20, 0x1E],
        'W' => [0x7E, 0x40, 0x38, 0x40, 0x7E],
        'X' => [0x42, 0x24, 0x18, 0x24, 0x42],
        'Y' => [0x02, 0x04, 0x78, 0x04, 0x02],
        'Z' => [0x42, 0x62, 0x52, 0x4A, 0x46],
        '0' => [0x3E, 0x51, 0x49, 0x45, 0x3E],
        '1' => [0x00, 0x42, 0x7E, 0x40, 0x00],
        '2' => [0x42, 0x62, 0x52, 0x4A, 0x46],
        '3' => [0x22, 0x49, 0x49, 0x49, 0x36],
        '4' => [0x18, 0x14, 0x12, 0x7E, 0x10],
        '5' => [0x2E, 0x4A, 0x4A, 0x4A, 0x32],
        '6' => [0x3C, 0x4A, 0x4A, 0x4A, 0x30],
        '7' => [0x02, 0x72, 0x0A, 0x06, 0x02],
        '8' => [0x36, 0x49, 0x49, 0x49, 0x36],
        '9' => [0x06, 0x49, 0x49, 0x49, 0x3E],
        '=' => [0x14, 0x14, 0x14, 0x14, 0x14],
        _ => [0x00; 5],
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioSynth {
    sample_rate: u32,
    phase: f32,
    coin_timer: f32,
    action_timer: f32,
    action_freq: f32,
    bg_phase: f32,
}

impl AudioSynth {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            phase: 0.0,
            coin_timer: 0.0,
            action_timer: 0.0,
            action_freq: 0.0,
            bg_phase: 0.0,
        }
    }

    pub fn trigger_coin(&mut self) {
        self.coin_timer = 0.23;
    }

    pub fn trigger_action(&mut self, freq: f32) {
        self.action_freq = freq;
        self.action_timer = 0.1;
    }

    fn validate_sample_rate(&self, expected_sample_rate: u32) -> Result<(), String> {
        if self.sample_rate != expected_sample_rate {
            return Err(format!(
                "CPS audio synth sample rate {} does not match runtime sample rate {expected_sample_rate}",
                self.sample_rate
            ));
        }

        let values = [
            ("phase", self.phase),
            ("coin timer", self.coin_timer),
            ("action timer", self.action_timer),
            ("action frequency", self.action_freq),
            ("background phase", self.bg_phase),
        ];
        for (name, value) in values {
            if !value.is_finite() {
                return Err(format!("CPS audio synth {name} is not finite"));
            }
        }

        let phase_range = 0.0..=std::f32::consts::TAU;
        if !phase_range.contains(&self.phase) || !phase_range.contains(&self.bg_phase) {
            return Err("CPS audio synth phase is outside the valid range".to_string());
        }
        if !(0.0..=0.23).contains(&self.coin_timer) {
            return Err("CPS audio synth coin timer is outside the valid range".to_string());
        }
        if !(0.0..=0.1).contains(&self.action_timer) {
            return Err("CPS audio synth action timer is outside the valid range".to_string());
        }
        if !(0.0..=self.sample_rate as f32 / 2.0).contains(&self.action_freq) {
            return Err("CPS audio synth action frequency is outside the valid range".to_string());
        }
        if self.action_timer > 0.0 && self.action_freq == 0.0 {
            return Err("CPS audio synth active action has no frequency".to_string());
        }
        Ok(())
    }

    fn mix_samples(&mut self, output: &mut [f32]) {
        for output_sample in output {
            let mut sample = 0.0f32;
            self.bg_phase += (2.0 * std::f32::consts::PI * 130.81) / self.sample_rate as f32;
            if self.bg_phase > 2.0 * std::f32::consts::PI {
                self.bg_phase -= 2.0 * std::f32::consts::PI;
            }
            sample += self.bg_phase.sin() * 0.04;

            if self.coin_timer > 0.0 {
                let freq = if self.coin_timer > 0.15 {
                    987.77
                } else {
                    1318.51
                };
                self.phase += (2.0 * std::f32::consts::PI * freq) / self.sample_rate as f32;
                if self.phase > 2.0 * std::f32::consts::PI {
                    self.phase -= 2.0 * std::f32::consts::PI;
                }
                sample += if self.phase.sin() > 0.0 { 0.1 } else { -0.1 };
                self.coin_timer = (self.coin_timer - 1.0 / self.sample_rate as f32).max(0.0);
            }

            if self.action_timer > 0.0 && self.action_freq > 0.0 {
                self.phase +=
                    (2.0 * std::f32::consts::PI * self.action_freq) / self.sample_rate as f32;
                if self.phase > 2.0 * std::f32::consts::PI {
                    self.phase -= 2.0 * std::f32::consts::PI;
                }
                let val = (self.phase / (2.0 * std::f32::consts::PI)).fract() * 2.0 - 1.0;
                sample += val.abs() * 0.15 - 0.075;
                self.action_timer = (self.action_timer - 1.0 / self.sample_rate as f32).max(0.0);
            }

            *output_sample = (sample.clamp(-1.0, 1.0) + *output_sample).clamp(-1.0, 1.0);
        }
    }

    #[cfg(test)]
    fn generate_samples(&mut self, count: usize) -> Vec<f32> {
        let mut output = vec![0.0; count];
        self.mix_samples(&mut output);
        output
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CpsMachineState {
    frame: u64,
    cpu_cycles: u64,
    m68k_cycle_debt: u32,
    z80_cycle_debt: u32,
    z80_cycle_remainder: u32,
    audio_sample_remainder: u32,
    cpu_state: Cpu68000State,
    bus_runtime: CpsBusRuntime,
    z80_sound: CpsSoundState,
    last_input: CpsFrameInput,
    audio_synth: AudioSynth,
    /// Construction-time hardware configuration; restore validates but never copies it into a bus.
    cps_b_research_overlay: CpsBResearchOverlay,
}

impl CpsMachineState {
    fn validate_timing(&self, m68k_cycles_per_frame: u32) -> Result<(), String> {
        if self.m68k_cycle_debt >= m68k_cycles_per_frame {
            return Err("CPS save state has invalid 68000 cycle debt".to_string());
        }
        if self.z80_cycle_debt >= MAX_Z80_CYCLE_DEBT {
            return Err("CPS save state has invalid Z80 cycle debt".to_string());
        }
        if self.z80_cycle_remainder >= FRAME_RATE_NUMERATOR
            || self.audio_sample_remainder >= FRAME_RATE_NUMERATOR
        {
            return Err("CPS save state has an invalid fractional frame clock".to_string());
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct CpsSaveState {
    cartridge_digest: [u8; 32],
    machine: CpsMachineState,
    boot_probe_recorder: BootProbeRecorder,
}

fn next_frame_units(units_per_second: u32, remainder: &mut u32) -> u32 {
    let scaled =
        u64::from(units_per_second) * u64::from(FRAME_RATE_DENOMINATOR) + u64::from(*remainder);
    let divisor = u64::from(FRAME_RATE_NUMERATOR);
    *remainder = (scaled % divisor) as u32;
    (scaled / divisor) as u32
}

fn encode_save_state(state: &CpsSaveState) -> Result<Vec<u8>, String> {
    SAVE_STATE_ARTIFACT_FORMAT
        .encode_serde::<SAVE_STATE_PAYLOAD_LIMIT, _>(state)
        .map_err(|error| format!("serialize CPS save state: {error}"))
}

fn decode_save_state(data: &[u8]) -> Result<CpsSaveState, String> {
    SAVE_STATE_ARTIFACT_FORMAT
        .decode_serde::<SAVE_STATE_PAYLOAD_LIMIT, CpsSaveState>(data)
        .map_err(|error| format!("deserialize CPS save state: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::write_be32;
    use crate::research::cps1_1941::Cps1ResearchRuntimeProbeCartridge;
    use sha2::{Digest, Sha256};

    fn program_cartridge(marker: u8) -> CpsCartridge {
        let mut program = vec![0u8; 0x400];
        write_be32(&mut program, 0, 0x00ff_ff00);
        write_be32(&mut program, 4, 0x0000_0200);
        write_be32(&mut program, (24 + 2) * 4, 0x0000_0300);
        program[0x200..0x202].copy_from_slice(&[0x60, 0xfe]);
        program[0x210] = marker;
        program[0x300..0x302].copy_from_slice(&[0x60, 0xfe]);
        CpsCartridge::from_program_bytes(&program).unwrap()
    }

    pub(super) fn test_console() -> CpsConsole {
        CpsConsole::from_cartridge(program_cartridge(0)).unwrap()
    }

    pub(super) fn research_overlay_console() -> CpsConsole {
        CpsConsole::from_cps1_1941_research_runtime_probe(
            Cps1ResearchRuntimeProbeCartridge::synthetic_for_test(),
        )
        .unwrap()
    }

    pub(super) fn default_research_fixture_console() -> CpsConsole {
        let fixture = Cps1ResearchRuntimeProbeCartridge::synthetic_for_test();
        CpsConsole::from_cartridge(fixture.cartridge()).unwrap()
    }

    #[test]
    fn console_remains_send_for_the_arcade_runtime_owner() {
        fn assert_send<T: Send>() {}

        assert_send::<CpsConsole>();
    }

    fn sf2_profile_console() -> CpsConsole {
        let mut cartridge = program_cartridge(0);
        cartridge.layout_id = Some("sf2".to_owned());
        CpsConsole::from_cartridge(cartridge).unwrap()
    }

    fn cps1_1941_profile_console() -> CpsConsole {
        let mut cartridge = program_cartridge(0);
        cartridge.layout_id = Some("1941".to_owned());
        CpsConsole::from_cartridge(cartridge).unwrap()
    }

    fn oki_sample_rom(data: &[u8]) -> Arc<[u8]> {
        const SAMPLE_START: usize = 0x100;

        assert!(data.len() >= 2);
        let sample_end = SAMPLE_START + data.len() - 1;
        let mut rom = vec![0; (sample_end + 1).max(0x400)];
        for (offset, value) in [(0, SAMPLE_START), (3, sample_end)] {
            rom[offset] = ((value >> 16) & 0xff) as u8;
            rom[offset + 1] = ((value >> 8) & 0xff) as u8;
            rom[offset + 2] = (value & 0xff) as u8;
        }
        rom[SAMPLE_START..=sample_end].copy_from_slice(data);
        Arc::from(rom)
    }

    #[test]
    fn console_starts_from_real_reset_vectors() {
        let console = test_console();

        assert_eq!(console.frame(), 0);
        assert_eq!(console.cpu_cycles(), 0);
        assert_eq!(console.cpu().pc(), 0x200);
        assert_eq!(console.cpu().bus().read32(0), 0x00ff_ff00);
        assert_eq!(console.cpu().bus().read32(4), 0x200);
        assert_eq!(console.framebuffer().len(), FRAME_BUFFER_LEN);
        assert!(console.audio_samples.is_empty());
    }

    #[test]
    fn registered_layout_exposes_presentation_rotation_without_rotating_raw_framebuffer() {
        let console = cps1_1941_profile_console();

        assert_eq!(
            console.display_rotation(),
            CpsDisplayRotation::CounterClockwise90
        );
        assert_eq!(console.framebuffer().len(), FRAME_BUFFER_LEN);
        assert_eq!(
            sf2_profile_console().display_rotation(),
            CpsDisplayRotation::None
        );
    }

    #[test]
    fn registered_runtime_consumes_exact_profile_and_masks_unwired_inputs() {
        let mut console = cps1_1941_profile_console();
        assert_eq!(
            console.runtime_profile(),
            crate::romdb::CPS1_1941_LAYOUT.runtime_profile
        );

        let all_actions = crate::input::ArcadeButtons {
            lp: true,
            mp: true,
            hp: true,
            lk: true,
            mk: true,
            hk: true,
            ..crate::input::ArcadeButtons::default()
        };
        console
            .run_soak_frame(CpsFrameInput {
                player1: all_actions,
                player2: all_actions,
            })
            .unwrap();

        for player in [console.last_input.player1, console.last_input.player2] {
            assert!(player.lp);
            assert!(player.mp);
            assert!(!player.hp);
            assert!(!player.lk);
            assert!(!player.mk);
            assert!(!player.hk);
        }
    }

    #[test]
    fn registered_runtime_rejects_scheduler_and_audio_clock_mismatches() {
        let mut wrong_main_clock = crate::romdb::SF2_LAYOUT.runtime_profile;
        wrong_main_clock.clocks.main_cpu_hz -= 1;
        let error = validate_registered_runtime_profile(wrong_main_clock).unwrap_err();
        assert!(error.contains("main CPU clock"));

        let mut wrong_oki_clock = crate::romdb::SF2_LAYOUT.runtime_profile;
        wrong_oki_clock.clocks.msm6295_hz = Z80_CLOCK_HZ;
        let error = validate_registered_runtime_profile(wrong_oki_clock).unwrap_err();
        assert!(error.contains("MSM6295 oscillator clock"));

        let developer = test_console();
        assert_eq!(
            developer.runtime_profile(),
            crate::romdb::DEFAULT_CPS_RUNTIME_PROFILE
        );
        assert!(!developer.runtime_profile().is_supported_by_current_core());
    }

    #[test]
    fn fractional_clocks_are_exact_over_one_rate_period() {
        for units_per_second in [AUDIO_SAMPLE_RATE, Z80_CLOCK_HZ] {
            let mut remainder = 0;
            let produced: u64 = (0..FRAME_RATE_NUMERATOR)
                .map(|_| u64::from(next_frame_units(units_per_second, &mut remainder)))
                .sum();

            assert_eq!(
                produced,
                u64::from(units_per_second) * u64::from(FRAME_RATE_DENOMINATOR)
            );
            assert_eq!(remainder, 0);
        }
    }

    #[test]
    fn frame_summary_reports_core_audio_and_transient_oki_voice_evidence() {
        let mut console = test_console();
        let program = [
            0x3e, 0x80, // LD A,80: select sample 0
            0x32, 0x02, 0xf0, // LD (F002),A
            0x3e, 0x10, // LD A,10: start voice 0 at volume 0
            0x32, 0x02, 0xf0, // LD (F002),A
            0x76, // HALT
        ];
        let mut audio_rom = vec![0; 0x18_000];
        audio_rom[..program.len()].copy_from_slice(&program);
        console.z80_sound = CpsSound::from_roms(
            Arc::from(audio_rom),
            oki_sample_rom(&[0x77; 2]),
            AUDIO_SAMPLE_RATE,
        );

        let summary = console.run_soak_frame(CpsFrameInput::default()).unwrap();

        assert_eq!(summary.ym_nonzero_samples, 0);
        assert!(summary.oki_nonzero_samples > 0);
        assert!(summary.oki_nonzero_samples <= summary.sound_sample_count);
        assert_eq!(summary.oki_active_voice_peak, 1);
        assert_eq!(summary.oki_active_voice_now, 0);
    }

    #[test]
    fn frame_advance_uses_exact_cps_timing_and_fractional_audio() {
        let mut console = test_console();
        let mut sample_counts = Vec::new();

        for _ in 0..3 {
            let summary = console.run_frame(CpsFrameInput::default()).unwrap();
            sample_counts.push(summary.sound_sample_count);
            assert_eq!(
                summary.cpu_cycles,
                summary.frame * u64::from(CPU_CYCLES_PER_FRAME)
            );
            assert_eq!(
                console.drain_audio_samples().len(),
                summary.sound_sample_count
            );
        }

        assert_eq!(sample_counts, [739, 739, 740]);
        assert_eq!(console.frame(), 3);
        assert_eq!(console.cpu_cycles(), 3 * u64::from(CPU_CYCLES_PER_FRAME));
        assert!(console.m68k_cycle_debt < CPU_CYCLES_PER_FRAME);
        let scheduled_z80_cycles =
            console.frame() * u64::from(Z80_CLOCK_HZ) * u64::from(FRAME_RATE_DENOMINATOR)
                / u64::from(FRAME_RATE_NUMERATOR);
        assert_eq!(
            console.z80_sound.cycle_count_for_test(),
            scheduled_z80_cycles + u64::from(console.z80_cycle_debt)
        );
        assert!(console.z80_cycle_debt < MAX_Z80_CYCLE_DEBT);
    }

    #[test]
    fn vblank_boundary_delivers_irq2_instead_of_skipping_the_last_slice() {
        let mut console = test_console();
        let mut state = console.cpu.export_state();
        state.int_mask = 0;
        console.cpu.import_state(&state).unwrap();

        console
            .run_soak_frame(CpsFrameInput::default())
            .expect("advance through the vblank boundary");

        let state = console.cpu.export_state();
        assert_eq!(state.irq_level, 2);
        assert_eq!(state.int_mask, 0x0200);
        assert_eq!(state.pending_irq_mask & (1 << (2 - 1)), 0);
    }

    #[test]
    fn soak_frames_advance_the_one_frame_object_latch() {
        let mut console = test_console();
        console.cpu.bus_mut().write8(0x920000, 0x12);
        assert_eq!(console.cpu.bus().gfx().buffered_obj_byte(0), 0);

        console
            .run_soak_frame(CpsFrameInput::default())
            .expect("soak frame");
        assert_eq!(console.cpu.bus().gfx().buffered_obj_byte(0), 0x12);

        console.cpu.bus_mut().write8(0x920000, 0x34);
        assert_eq!(console.cpu.bus().gfx().buffered_obj_byte(0), 0x12);
        console
            .run_soak_frame(CpsFrameInput::default())
            .expect("second soak frame");
        assert_eq!(console.cpu.bus().gfx().buffered_obj_byte(0), 0x34);
    }

    #[test]
    fn save_state_roundtrip_restores_timing_bus_and_next_audio_count() {
        let mut source = test_console();
        source.cpu.bus_mut().write8(0x900123, 0x5a);
        for _ in 0..2 {
            source.run_frame(CpsFrameInput::default()).unwrap();
            let _ = source.drain_audio_samples();
        }
        let state = source.save_state().unwrap();

        let mut restored = test_console();
        restored.load_state(&state).unwrap();
        assert_eq!(restored.frame(), 2);
        assert_eq!(restored.cpu_cycles(), 2 * u64::from(CPU_CYCLES_PER_FRAME));
        assert_eq!(restored.cpu.bus().read8(0x900123), 0x5a);
        assert!(restored.audio_samples.is_empty());
        assert!(restored.framebuffer.iter().all(|&byte| byte == 0));

        let source_summary = source.run_frame(CpsFrameInput::default()).unwrap();
        let restored_summary = restored.run_frame(CpsFrameInput::default()).unwrap();
        assert_eq!(source_summary, restored_summary);
        assert_eq!(source.drain_audio_samples(), restored.drain_audio_samples());
        assert_eq!(source.save_state().unwrap(), restored.save_state().unwrap());
    }

    #[test]
    fn save_state_rejects_foreign_cartridge_without_mutation() {
        let source = test_console();
        let state = source.save_state().unwrap();
        let mut target = CpsConsole::from_cartridge(program_cartridge(1)).unwrap();
        target.run_frame(CpsFrameInput::default()).unwrap();
        let before = target.save_state().unwrap();

        assert!(
            target
                .load_state(&state)
                .unwrap_err()
                .contains("different cartridge")
        );
        assert_eq!(target.save_state().unwrap(), before);
    }

    pub(super) fn configured_research_console() -> CpsConsole {
        let mut source = research_overlay_console();
        source.cpu.bus_mut().write16(0x800122, 0x003e);
        source.cpu.bus_mut().write16(0x800168, 0x12fe);
        source.cpu.bus_mut().write16(0x914000, 0x7fff);
        source.cpu.bus_mut().write16(0x800172, 0x003f);
        source.cpu.bus_mut().write16(0x80010a, 0x9140);
        source
    }

    #[test]
    fn save_state_rejects_mismatched_cps_b_research_overlays() {
        let state = configured_research_console().save_state().unwrap();

        let mut matching_profile = research_overlay_console();
        matching_profile.load_state(&state).unwrap();
        assert_eq!(matching_profile.cpu.bus().read16(0x800160), 0x0005);
        assert_eq!(matching_profile.cpu.bus().gfx().layer_enable(), 0x3f);
        let restored_machine = matching_profile.capture_machine_state();
        assert_eq!(&restored_machine.bus_runtime.palette[..2], &[0x7f, 0xff]);

        let mut default_profile = default_research_fixture_console();
        let before = default_profile.save_state().unwrap();
        let error = default_profile.load_state(&state).unwrap_err();
        assert!(error.contains("CPS-B research overlay"), "{error}");
        assert_eq!(default_profile.save_state().unwrap(), before);
    }

    #[test]
    fn save_state_envelope_is_current_and_malformed_inputs_fail_transactionally() {
        const HEADER_LEN: usize = langameos_codec::ARTIFACT_HEADER_LEN;

        let mut console = test_console();
        console.run_frame(CpsFrameInput::default()).unwrap();
        let valid = console.save_state().unwrap();
        let before = valid.clone();

        assert_eq!(&valid[..8], b"LGCPSV11");
        assert_eq!(&valid[8..10], &1_u16.to_le_bytes());
        assert_eq!(&valid[10..12], &1_u16.to_le_bytes());
        assert_eq!(&valid[12..16], &11_u32.to_le_bytes());
        assert_eq!(
            u64::from_le_bytes(valid[16..24].try_into().unwrap()),
            u64::try_from(valid.len() - HEADER_LEN).unwrap()
        );
        let digest: [u8; 32] = Sha256::digest(&valid[HEADER_LEN..]).into();
        assert_eq!(&valid[24..HEADER_LEN], digest.as_slice());

        let assert_rejected_without_mutation =
            |console: &mut CpsConsole, input: &[u8], expected: &str| {
                let error = console.load_state(input).unwrap_err();
                assert!(error.contains(expected), "{error}");
                assert_eq!(console.save_state().unwrap(), before);
            };

        let mut invalid_magic = valid.clone();
        invalid_magic[..8].copy_from_slice(b"LGCPSST\0");
        assert_rejected_without_mutation(&mut console, &invalid_magic, "magic");

        let mut wrong_version = valid.clone();
        wrong_version[8..10].copy_from_slice(&2_u16.to_le_bytes());
        assert_rejected_without_mutation(&mut console, &wrong_version, "envelope version");

        let mut wrong_codec = valid.clone();
        wrong_codec[10..12].copy_from_slice(&2_u16.to_le_bytes());
        assert_rejected_without_mutation(&mut console, &wrong_codec, "artifact codec");

        let mut retired_schema = valid.clone();
        retired_schema[12..16].copy_from_slice(&10_u32.to_le_bytes());
        assert_rejected_without_mutation(&mut console, &retired_schema, "schema version");

        let mut oversized = valid[..HEADER_LEN].to_vec();
        oversized[16..24]
            .copy_from_slice(&(u64::try_from(SAVE_STATE_PAYLOAD_LIMIT).unwrap() + 1).to_le_bytes());
        assert_rejected_without_mutation(&mut console, &oversized, "exceeds limit");

        let mut corrupt = valid.clone();
        *corrupt.last_mut().unwrap() ^= 1;
        assert_rejected_without_mutation(&mut console, &corrupt, "integrity");

        let mut trailing = valid.clone();
        trailing.push(0);
        assert_rejected_without_mutation(&mut console, &trailing, "length mismatch");
        assert_rejected_without_mutation(&mut console, &valid[..HEADER_LEN - 1], "truncated");
    }

    #[test]
    fn machine_timing_validation_rejects_impossible_cycle_debt() {
        let mut state = test_console().capture_machine_state();
        state.m68k_cycle_debt = CPU_CYCLES_PER_FRAME;
        assert!(
            state
                .validate_timing(CPU_CYCLES_PER_FRAME)
                .unwrap_err()
                .contains("68000 cycle debt")
        );

        state.m68k_cycle_debt = 0;
        state.z80_cycle_debt = MAX_Z80_CYCLE_DEBT;
        assert!(
            state
                .validate_timing(CPU_CYCLES_PER_FRAME)
                .unwrap_err()
                .contains("Z80 cycle debt")
        );

        state.z80_cycle_debt = 0;
        state.z80_cycle_remainder = FRAME_RATE_NUMERATOR;
        assert!(
            state
                .validate_timing(CPU_CYCLES_PER_FRAME)
                .unwrap_err()
                .contains("fractional frame clock")
        );
    }

    #[test]
    fn frame_and_cycle_counter_overflow_are_reported_before_mutation() {
        let mut console = test_console();
        console.frame = u64::MAX;
        assert!(
            console
                .run_frame(CpsFrameInput::default())
                .unwrap_err()
                .contains("frame counter overflow")
        );

        console.frame = 0;
        console.cpu_cycles = u64::MAX;
        assert!(
            console
                .run_frame(CpsFrameInput::default())
                .unwrap_err()
                .contains("CPU cycle counter overflow")
        );
    }

    #[test]
    fn commercial_rom_regions_disable_the_developer_audio_synth() {
        let mut cartridge = program_cartridge(0);
        cartridge.rom_files.push("verified-chip.bin".to_owned());
        cartridge.z80_rom = Arc::from([0u8; 0x18000]);
        cartridge.oki_rom = Arc::from([0u8; 0x40000]);
        let console = CpsConsole::from_cartridge(cartridge).unwrap();

        assert!(!console.uses_synth_fallback());
    }

    #[test]
    fn developer_audio_synth_is_finite_bounded_and_state_validated() {
        let mut synth = AudioSynth::new(AUDIO_SAMPLE_RATE);
        synth.trigger_coin();
        synth.trigger_action(440.0);
        let samples = synth.generate_samples(1024);
        assert!(
            samples
                .iter()
                .all(|sample| sample.is_finite() && (-1.0..=1.0).contains(sample))
        );
        assert!(synth.validate_sample_rate(AUDIO_SAMPLE_RATE).is_ok());

        synth.phase = f32::NAN;
        assert!(
            synth
                .validate_sample_rate(AUDIO_SAMPLE_RATE)
                .unwrap_err()
                .contains("not finite")
        );
    }

    #[test]
    fn boot_probe_tracks_pc_video_and_layout_without_claiming_fixture_success() {
        let mut console = test_console();
        console.cpu.bus_mut().write8(0x900000, 1);
        console.run_frame(CpsFrameInput::default()).unwrap();

        let probe = console.boot_probe();
        assert_eq!(probe.frame, 1);
        assert_eq!(probe.layout_id, None);
        assert_eq!(probe.vram_nonzero_bytes, 1);
        #[cfg(not(feature = "debug-hud"))]
        {
            assert_eq!(probe.framebuffer_distinct_colors, 1);
            assert_eq!(probe.framebuffer_nonzero_pixels, 0);
            assert_eq!(probe.framebuffer_non_dominant_pixels, 0);
        }
        #[cfg(feature = "debug-hud")]
        {
            // The diagnostic HUD intentionally decorates the otherwise empty synthetic frame.
            // Pin its presence, not its evolving glyph palette or exact pixel count.
            assert!(probe.framebuffer_distinct_colors > 1);
            assert!(probe.framebuffer_nonzero_pixels > 0);
            assert!(probe.framebuffer_non_dominant_pixels > 0);
        }
    }

    fn pang3_program_cartridge() -> crate::CpsCartridge {
        let mut cartridge =
            crate::CpsCartridge::from_program_bytes(&[0; 32]).expect("program image");
        cartridge.layout_id = Some("pang3".to_owned());
        cartridge
    }

    #[test]
    fn pang3_console_nvram_round_trip_preserves_programmed_cells() {
        let mut console = CpsConsole::from_cartridge(pang3_program_cartridge())
            .expect("pang3 registered profile must construct");
        let erased = console
            .export_nvram()
            .expect("pang3 exposes the B-board 93C46");
        assert_eq!(erased.len(), 128);
        assert!(erased.iter().all(|byte| *byte == 0xff));

        let mut image = erased;
        image[10] = 0xa5;
        image[11] = 0x5a;
        console.import_nvram(&image).unwrap();
        assert_eq!(console.export_nvram().as_deref(), Some(image.as_slice()));

        let mut other =
            CpsConsole::from_cartridge(pang3_program_cartridge()).expect("second pang3 console");
        other.import_nvram(&image).unwrap();
        assert_eq!(other.export_nvram(), Some(image.clone()));
        assert!(other.import_nvram(&[0u8; 16]).is_err());
        assert_eq!(other.export_nvram(), Some(image));
    }

    #[test]
    fn console_dip_switch_api_round_trips_and_updates_ports() {
        let cartridge = crate::CpsCartridge::from_program_bytes(&[0; 32]).expect("program image");
        let mut console =
            CpsConsole::from_cartridge(cartridge).expect("layout-less program console");
        assert_eq!(console.dip_switches(), [0xff; 3]);

        console.set_dip_switches([0x12, 0x34, 0x56]);
        assert_eq!(console.dip_switches(), [0x12, 0x34, 0x56]);
        let bus = console.cpu().bus();
        assert_eq!(bus.read16(0x80001a), 0x12ff);
        assert_eq!(bus.read16(0x80001c), 0x34ff);
        assert_eq!(bus.read16(0x80001e), 0x56ff);
    }
}
