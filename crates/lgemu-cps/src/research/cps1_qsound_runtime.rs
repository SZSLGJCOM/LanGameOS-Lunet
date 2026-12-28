//! CPS-1 QSound board runtime (Dino, Warriors of Fate, Punisher, Slam Masters).
//!
//! This module stays outside `CpsConsole`: it joins a verified QSound 68000
//! image with the corresponding QSound D-board Z80 through the real Q-RAM
//! board map, then advances the two CPUs at their distinct board clocks. The
//! QSound DSP runs from a [`Cps2QSoundProgram`] (caller-supplied DL-1425
//! firmware or the builtin tables); the latch-only construction acts as a
//! silent DSP for diagnostics. The runtime has a versioned save state, and
//! `Clone` produces an independent board (both CPUs bound to one detached
//! Q-RAM), so rollback can checkpoint it. It exposes no P3 control surface.

use std::sync::Arc;

use crate::FRAME_BUFFER_LEN;
use crate::bus::CpsBus;
use crate::bus::CpsBusRuntime;
use crate::cartridge::CpsCartridge;
use crate::cpu::Cpu68000State;
use crate::cpu::{Cpu68000, FRAME_SLICES, TOTAL_SCANLINES, VBLANK_START_SCANLINE};
use crate::input::CpsFrameInput;
use crate::research::cps1_qsound::{
    CPS1_QSOUND_AUDIO_CPU_HZ, CPS1_QSOUND_AUDIO_CPU_T_STATES_PER_FRAME, Cps1QSoundAudioCpuProbe,
    Cps1QSoundAudioCpuSliceSummary, Cps1QSoundKabukiKey, Cps1QSoundMainboardResearch,
    Cps1QSoundSharedRam, Cps1QSoundSharedRamObservation,
};
use crate::research::cps1_qsound::{Cps1QSoundAudioCpuState, Cps1QSoundMainboardState};
use crate::romdb::{
    CPS1_QSOUND_CLOCK_PROFILE, CpsAudioBoardProfile, CpsEepromProfile, runtime_profile_for_layout,
};
use langameos_codec::ArtifactFormat;
use lgemu_cps2::{
    Cps2QSoundMode, Cps2QSoundProgram, Cps2QSoundStereoSample, load_qsound_firmware_from_path,
    load_qsound_firmware_from_rom_root,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// QSound main CPU cycles per CPS pixel scanline: 12 MHz / 8 MHz × 512 pixels.
pub const CPS1_QSOUND_MAIN_CPU_CYCLES_PER_SCANLINE: u32 = 768;
/// Exact 12 MHz main CPU budget for one 262-scanline CPS frame.
pub const CPS1_QSOUND_MAIN_CPU_CYCLES_PER_FRAME: u32 =
    CPS1_QSOUND_MAIN_CPU_CYCLES_PER_SCANLINE * TOTAL_SCANLINES;

const DSP_CLOCK: u64 = lgemu_cps2::CPS2_QSOUND_OUTPUT_CLOCK_HZ as u64;
const DSP_PERIOD: u64 =
    CPS1_QSOUND_AUDIO_CPU_HZ * lgemu_cps2::CPS2_QSOUND_OUTPUT_CLOCK_DIVISOR as u64;

/// Aggregate facts from one local QSound board frame. The fields establish CPU
/// progress and real shared-RAM traffic; they are not playability evidence.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Cps1QSoundResearchFrameSummary {
    pub frame: u64,
    pub main_cpu_pc: u32,
    pub audio_cpu_pc: u16,
    pub main_cpu_executed_cycles: u32,
    pub total_main_cpu_cycles: u64,
    pub audio_executed_t_states: u32,
    pub audio_steps: u32,
    pub audio_instructions: u32,
    pub audio_interrupt_edges: u32,
    pub audio_interrupts_accepted: u32,
    pub qsound_commands: u32,
    pub total_qsound_commands: u64,
    pub qsound_dsp_ready: bool,
    pub qram: Cps1QSoundSharedRamObservation,
}

const STATE_PAYLOAD_LIMIT: usize = 8 * 1024 * 1024;
/// Bump the version whenever [`Cps1QSoundRuntimeState`] changes shape.
const STATE_FORMAT: ArtifactFormat = ArtifactFormat::new(*b"LGCPS1QS", 1, STATE_PAYLOAD_LIMIT);

/// Versioned execution state. Media bytes and the framebuffer are excluded;
/// the cartridge identity and the QSound table source are bound.
#[derive(Serialize, Deserialize)]
struct Cps1QSoundRuntimeState {
    cartridge_digest: [u8; 32],
    frame: u64,
    total_main_cpu_cycles: u64,
    main_cycle_debt: u32,
    cpu: Cpu68000State,
    bus: CpsBusRuntime,
    mainboard: Cps1QSoundMainboardState,
    audio_cpu: Cps1QSoundAudioCpuState,
}

/// Two-board CPS-1 QSound runtime for exact registered QSound media.
///
/// It cannot be created through the normal CPS product route and exposes no
/// third-player input, qualification, or playability APIs.
pub struct Cps1QSoundResearchRuntime {
    cartridge: Arc<CpsCartridge>,
    cartridge_digest: [u8; 32],
    cpu: Cpu68000,
    audio_cpu: Cps1QSoundAudioCpuProbe,
    frame: u64,
    total_main_cpu_cycles: u64,
    main_cycle_debt: u32,
    framebuffer: Vec<u8>,
    // Like the framebuffer, these are presentation data for the current frame.
    frame_audio: Vec<Cps2QSoundStereoSample>,
}

impl Clone for Cps1QSoundResearchRuntime {
    /// `CpsBus::clone` detaches its own Q-RAM copy; the Z80 of the copy must be
    /// rebound to that same copy, or the clone's CPUs would disagree on Q-RAM
    /// and the clone's Z80 would keep writing into the original board.
    fn clone(&self) -> Self {
        let cpu = self.cpu.clone();
        let mut audio_cpu = self.audio_cpu.clone();
        if let Some(shared_ram) = cpu.bus().qsound_shared_ram() {
            audio_cpu.rebind_shared_ram(shared_ram);
        }
        Self {
            cartridge: Arc::clone(&self.cartridge),
            cartridge_digest: self.cartridge_digest,
            cpu,
            audio_cpu,
            frame: self.frame,
            total_main_cpu_cycles: self.total_main_cpu_cycles,
            main_cycle_debt: self.main_cycle_debt,
            framebuffer: self.framebuffer.clone(),
            frame_audio: self.frame_audio.clone(),
        }
    }
}

impl std::fmt::Debug for Cps1QSoundResearchRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Cps1QSoundResearchRuntime")
            .field("layout_id", &self.cartridge.layout_id)
            .field("frame", &self.frame)
            .field("main_cpu_pc", &self.cpu.pc())
            .field("audio_cpu_pc", &self.audio_cpu.pc())
            .field("total_main_cpu_cycles", &self.total_main_cpu_cycles)
            .field(
                "total_qsound_commands",
                &self.audio_cpu.total_qsound_commands(),
            )
            .finish_non_exhaustive()
    }
}

impl Cps1QSoundResearchRuntime {
    /// Creates the isolated runtime from an already byte-verified QSound
    /// cartridge. Every regional revision requires explicit review.
    pub fn from_verified_cartridge(
        cartridge: impl Into<Arc<CpsCartridge>>,
        key: Cps1QSoundKabukiKey,
    ) -> Result<Self, String> {
        let cartridge = cartridge.into();
        let layout_id = cartridge.layout_id.as_deref().ok_or_else(|| {
            "CPS-1 QSound research runtime requires an exact registered media layout".to_owned()
        })?;
        require_reviewed_qsound_layout(layout_id)?;
        let profile = runtime_profile_for_layout(Some(layout_id));
        if profile.clocks != CPS1_QSOUND_CLOCK_PROFILE
            || !matches!(profile.audio_board, CpsAudioBoardProfile::QSound)
            || !matches!(profile.eeprom, CpsEepromProfile::Eeprom93C46EightBit)
        {
            return Err(format!(
                "CPS-1 layout {layout_id} does not declare the required QSound D-board runtime profile"
            ));
        }
        if cartridge.z80_rom.len() != 0x28_000 {
            return Err(format!(
                "CPS-1 QSound layout {layout_id} has {} audio CPU bytes; Dino/WOF D-board media requires 0x28000 bytes",
                cartridge.z80_rom.len()
            ));
        }
        if !matches!(cartridge.qsound_samples.len(), 0x20_0000 | 0x40_0000) {
            return Err(format!(
                "CPS-1 QSound layout {layout_id} has {} QSound sample bytes; the D-board carries 0x200000 or 0x400000 bytes",
                cartridge.qsound_samples.len()
            ));
        }
        if !cartridge.oki_rom.is_empty() {
            return Err(format!(
                "CPS-1 QSound layout {layout_id} incorrectly carries MSM6295 sample media"
            ));
        }

        let shared_ram = Cps1QSoundSharedRam::new();
        let mainboard = Cps1QSoundMainboardResearch::new(shared_ram.clone());
        let bus = CpsBus::new_cps1_qsound_research_runtime(Arc::clone(&cartridge), mainboard);
        let mut cpu = Cpu68000::new(bus);
        cpu.reset(cartridge.as_ref());
        let audio_cpu = Cps1QSoundAudioCpuProbe::new_with_shared_ram(
            layout_id,
            Arc::clone(&cartridge.z80_rom),
            key,
            shared_ram,
        )?;

        Ok(Self {
            cartridge_digest: cartridge.identity_digest(),
            cartridge,
            cpu,
            audio_cpu,
            frame: 0,
            total_main_cpu_cycles: 0,
            main_cycle_debt: 0,
            framebuffer: vec![0; FRAME_BUFFER_LEN],
            frame_audio: Vec::new(),
        })
    }

    /// Same as [`Self::from_verified_cartridge`], but connects the shared
    /// Capcom DL-1425 HLE, driven by `program` (caller-owned firmware or the
    /// builtin tables), to the cartridge's QSound sample region. Firmware is
    /// never embedded or discovered here.
    pub fn from_verified_cartridge_with_firmware(
        cartridge: impl Into<Arc<CpsCartridge>>,
        key: Cps1QSoundKabukiKey,
        program: impl Into<Cps2QSoundProgram>,
    ) -> Result<Self, String> {
        let cartridge = cartridge.into();
        let layout_id = cartridge.layout_id.as_deref().ok_or_else(|| {
            "CPS-1 QSound research runtime requires an exact registered media layout".to_owned()
        })?;
        require_reviewed_qsound_layout(layout_id)?;
        let profile = runtime_profile_for_layout(Some(layout_id));
        if profile.clocks != CPS1_QSOUND_CLOCK_PROFILE
            || !matches!(profile.audio_board, CpsAudioBoardProfile::QSound)
            || !matches!(profile.eeprom, CpsEepromProfile::Eeprom93C46EightBit)
        {
            return Err(format!(
                "CPS-1 layout {layout_id} does not declare the required QSound D-board runtime profile"
            ));
        }
        if cartridge.z80_rom.len() != 0x28_000 {
            return Err(format!(
                "CPS-1 QSound layout {layout_id} has {} audio CPU bytes; Dino/WOF D-board media requires 0x28000 bytes",
                cartridge.z80_rom.len()
            ));
        }
        if !matches!(cartridge.qsound_samples.len(), 0x20_0000 | 0x40_0000) {
            return Err(format!(
                "CPS-1 QSound layout {layout_id} has {} QSound sample bytes; the D-board carries 0x200000 or 0x400000 bytes",
                cartridge.qsound_samples.len()
            ));
        }
        if !cartridge.oki_rom.is_empty() {
            return Err(format!(
                "CPS-1 QSound layout {layout_id} incorrectly carries MSM6295 sample media"
            ));
        }

        let shared_ram = Cps1QSoundSharedRam::new();
        let mainboard = Cps1QSoundMainboardResearch::new(shared_ram.clone());
        let bus = CpsBus::new_cps1_qsound_research_runtime(Arc::clone(&cartridge), mainboard);
        let mut cpu = Cpu68000::new(bus);
        cpu.reset(cartridge.as_ref());
        let audio_cpu = Cps1QSoundAudioCpuProbe::new_with_shared_ram_and_firmware(
            layout_id,
            Arc::clone(&cartridge.z80_rom),
            key,
            shared_ram,
            program.into(),
            Arc::clone(&cartridge.qsound_samples),
        )?;

        Ok(Self {
            cartridge_digest: cartridge.identity_digest(),
            cartridge,
            cpu,
            audio_cpu,
            frame: 0,
            total_main_cpu_cycles: 0,
            main_cycle_debt: 0,
            framebuffer: vec![0; FRAME_BUFFER_LEN],
            frame_audio: Vec::new(),
        })
    }

    /// Loads DL-1425 from an explicit `qsound.zip` / `dl-1425.bin` / raw dump
    /// path (competitor device-ROM contract) then builds the coupled runtime.
    pub fn from_verified_cartridge_with_firmware_path(
        cartridge: impl Into<Arc<CpsCartridge>>,
        key: Cps1QSoundKabukiKey,
        firmware_path: &Path,
    ) -> Result<Self, String> {
        let firmware = load_qsound_firmware_from_path(firmware_path)
            .map_err(|error| format!("CPS-1 QSound firmware load failed: {error}"))?;
        Self::from_verified_cartridge_with_firmware(cartridge, key, firmware)
    }

    /// Loads DL-1425 from competitor rompath layout beside `rom_root`
    /// (`qsound.zip` or `dl-1425.bin`) then builds the coupled runtime.
    pub fn from_verified_cartridge_with_firmware_rom_root(
        cartridge: impl Into<Arc<CpsCartridge>>,
        key: Cps1QSoundKabukiKey,
        rom_root: &Path,
    ) -> Result<Self, String> {
        let firmware = load_qsound_firmware_from_rom_root(rom_root)
            .map_err(|error| format!("CPS-1 QSound firmware load failed: {error}"))?;
        Self::from_verified_cartridge_with_firmware(cartridge, key, firmware)
    }

    pub fn qsound_output_connected(&self) -> bool {
        self.audio_cpu.qsound_output_connected()
    }

    /// Table source of the connected QSound DSP; `None` when latch-only.
    pub fn qsound_mode(&self) -> Option<Cps2QSoundMode> {
        self.audio_cpu.qsound_mode()
    }

    /// Identity of the connected QSound table source; `None` when latch-only.
    pub fn qsound_program_identity_sha256(&self) -> Option<[u8; 32]> {
        self.audio_cpu.qsound_program_identity_sha256()
    }

    /// Encodes the complete board execution state (both CPUs, Q-RAM, EEPROM,
    /// QSound DSP and clocks). The framebuffer is presentation and excluded.
    pub fn save_state(&self) -> Result<Vec<u8>, String> {
        let (bus, mainboard) = self.cpu.bus().qsound_board_snapshot()?;
        let state = Cps1QSoundRuntimeState {
            cartridge_digest: self.cartridge_digest,
            frame: self.frame,
            total_main_cpu_cycles: self.total_main_cpu_cycles,
            main_cycle_debt: self.main_cycle_debt,
            cpu: self.cpu.export_state(),
            bus,
            mainboard,
            audio_cpu: self.audio_cpu.export_state()?,
        };
        STATE_FORMAT
            .encode_serde::<STATE_PAYLOAD_LIMIT, _>(&state)
            .map_err(|error| format!("serialize CPS-1 QSound state: {error}"))
    }

    /// Restores [`Self::save_state`] output from the same cartridge and QSound
    /// table source. The restore is staged on a copy, so a rejected state
    /// leaves this runtime unchanged.
    pub fn load_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        let state: Cps1QSoundRuntimeState = STATE_FORMAT
            .decode_serde::<STATE_PAYLOAD_LIMIT, _>(bytes)
            .map_err(|error| format!("deserialize CPS-1 QSound state: {error}"))?;
        if state.cartridge_digest != self.cartridge_digest {
            return Err("CPS-1 QSound state belongs to a different cartridge".to_owned());
        }
        if state.main_cycle_debt >= CPS1_QSOUND_MAIN_CPU_CYCLES_PER_FRAME {
            return Err("CPS-1 QSound state has invalid 68000 cycle debt".to_owned());
        }
        let mut staged = self.clone();
        staged.cpu.import_state(&state.cpu)?;
        staged
            .cpu
            .bus_mut()
            .restore_qsound_board(&state.bus, &state.mainboard)?;
        staged.audio_cpu.import_state(state.audio_cpu)?;
        staged.frame = state.frame;
        staged.total_main_cpu_cycles = state.total_main_cpu_cycles;
        staged.main_cycle_debt = state.main_cycle_debt;
        staged.framebuffer.fill(0);
        staged.frame_audio.clear();
        *self = staged;
        Ok(())
    }

    /// Persistent D-board 93C46 cell image (128 bytes) for host NVRAM files.
    pub fn export_nvram(&self) -> Option<Vec<u8>> {
        self.cpu.bus().export_nvram()
    }

    /// Restores a previously exported D-board 93C46 cell image.
    pub fn import_nvram(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.cpu.bus_mut().import_nvram(bytes)
    }

    /// Current DSWA / DSWB / DSWC bytes as the 68000 reads them at
    /// `0x80001A`, `0x80001C` and `0x80001E`.
    pub fn dip_switches(&self) -> [u8; 3] {
        self.cpu.bus().dip_switches()
    }

    /// Replaces the three cabinet DIP switch bytes. The next port read
    /// observes the new values. Save-state already carries this field
    /// inside [`CpsBusRuntime`]; this is not a new archive format.
    pub fn set_dip_switches(&mut self, switches: [u8; 3]) {
        self.cpu.bus_mut().set_dip_switches(switches);
    }

    /// Drains the current frame's DL-1425 samples before clocking any extra
    /// samples requested by standalone callers. Reading a full frame after
    /// running it therefore never clocks the DSP twice.
    /// Latch-only runtimes fail closed instead of inventing firmware.
    pub fn render_qsound_samples(
        &mut self,
        output: &mut [Cps2QSoundStereoSample],
    ) -> Result<(), String> {
        let buffered = output.len().min(self.frame_audio.len());
        output[..buffered].copy_from_slice(&self.frame_audio[..buffered]);
        self.frame_audio.drain(..buffered);
        self.audio_cpu
            .render_qsound_samples(&mut output[buffered..])
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    pub fn main_cpu_pc(&self) -> u32 {
        self.cpu.pc()
    }

    pub fn audio_cpu_pc(&self) -> u16 {
        self.audio_cpu.pc()
    }

    pub fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }

    pub fn cartridge(&self) -> &Arc<CpsCartridge> {
        &self.cartridge
    }

    pub fn total_main_cpu_cycles(&self) -> u64 {
        self.total_main_cpu_cycles
    }

    pub fn run_frame(
        &mut self,
        input: CpsFrameInput,
    ) -> Result<Cps1QSoundResearchFrameSummary, String> {
        self.run_frame_with_presentation(input, true)
    }

    /// Runs one frame without composing the framebuffer, for rollback re-simulation of frames
    /// that are never presented. CPU, raster, OBJ-latch and audio steps are those of
    /// [`Self::run_frame`]; rendering only fills presentation pixels and per-render scratch.
    pub fn run_frame_without_presentation(
        &mut self,
        input: CpsFrameInput,
    ) -> Result<Cps1QSoundResearchFrameSummary, String> {
        self.run_frame_with_presentation(input, false)
    }

    fn run_frame_with_presentation(
        &mut self,
        input: CpsFrameInput,
        render_frame: bool,
    ) -> Result<Cps1QSoundResearchFrameSummary, String> {
        let next_frame = self
            .frame
            .checked_add(1)
            .ok_or_else(|| "CPS-1 QSound research frame counter overflow".to_owned())?;
        let next_total_main_cpu_cycles = self
            .total_main_cpu_cycles
            .checked_add(u64::from(CPS1_QSOUND_MAIN_CPU_CYCLES_PER_FRAME))
            .ok_or_else(|| "CPS-1 QSound research main CPU cycle counter overflow".to_owned())?;

        let input = input
            .for_profile(runtime_profile_for_layout(self.cartridge.layout_id.as_deref()).input);
        self.cpu.bus_mut().input_mut().set_frame_input(input);

        let main_slice = CPS1_QSOUND_MAIN_CPU_CYCLES_PER_FRAME / FRAME_SLICES;
        let mut main_cycles_this_frame = self.main_cycle_debt;
        let mut next_scanline = 0_u32;
        let mut completed_audio_slices = 0_u32;
        let mut main_cpu_executed_cycles = 0_u32;
        let mut audio_summary = Cps1QSoundAudioCpuSliceSummary::default();
        self.frame_audio.clear();
        // Every saved frame spans an exact number of Z80 T-states. Rebuild
        // the fractional sample phase from that same clock on rollback.
        let mut dsp_phase = (u128::from(self.frame)
            * u128::from(CPS1_QSOUND_AUDIO_CPU_T_STATES_PER_FRAME)
            * u128::from(DSP_CLOCK)
            % u128::from(DSP_PERIOD)) as u64;

        self.process_raster_scanline(next_scanline, render_frame);
        next_scanline += 1;

        while main_cycles_this_frame < CPS1_QSOUND_MAIN_CPU_CYCLES_PER_FRAME {
            let next_raster_boundary = next_scanline
                .saturating_mul(CPS1_QSOUND_MAIN_CPU_CYCLES_PER_SCANLINE)
                .min(CPS1_QSOUND_MAIN_CPU_CYCLES_PER_FRAME);
            let next_audio_boundary = (completed_audio_slices + 1)
                .saturating_mul(main_slice)
                .min(CPS1_QSOUND_MAIN_CPU_CYCLES_PER_FRAME);
            let execution_end = next_raster_boundary.min(next_audio_boundary);
            let budget = execution_end.saturating_sub(main_cycles_this_frame) as i32;
            let used = self.cpu.execute(budget);
            main_cpu_executed_cycles = main_cpu_executed_cycles
                .checked_add(used)
                .ok_or_else(|| "CPS-1 QSound research frame CPU budget overflow".to_owned())?;
            if used == 0 {
                main_cycles_this_frame = execution_end;
            } else {
                main_cycles_this_frame = main_cycles_this_frame.saturating_add(used);
            }

            while next_scanline < TOTAL_SCANLINES
                && main_cycles_this_frame
                    >= next_scanline.saturating_mul(CPS1_QSOUND_MAIN_CPU_CYCLES_PER_SCANLINE)
            {
                self.process_raster_scanline(next_scanline, render_frame);
                next_scanline += 1;
            }

            while completed_audio_slices < FRAME_SLICES
                && main_cycles_this_frame >= (completed_audio_slices + 1).saturating_mul(main_slice)
            {
                let audio_slice_start = completed_audio_slices
                    .saturating_mul(CPS1_QSOUND_AUDIO_CPU_T_STATES_PER_FRAME)
                    / FRAME_SLICES;
                let audio_slice_end = (completed_audio_slices + 1)
                    .saturating_mul(CPS1_QSOUND_AUDIO_CPU_T_STATES_PER_FRAME)
                    / FRAME_SLICES;
                self.advance_audio_slice(
                    audio_slice_end.saturating_sub(audio_slice_start),
                    &mut dsp_phase,
                    &mut audio_summary,
                )?;
                completed_audio_slices += 1;
            }
        }

        while next_scanline < TOTAL_SCANLINES {
            self.process_raster_scanline(next_scanline, render_frame);
            next_scanline += 1;
        }
        self.audio_cpu.advance_research_frame_boundary()?;

        self.frame = next_frame;
        self.total_main_cpu_cycles = next_total_main_cpu_cycles;
        self.main_cycle_debt =
            main_cycles_this_frame.saturating_sub(CPS1_QSOUND_MAIN_CPU_CYCLES_PER_FRAME);

        let qram = self
            .cpu
            .bus()
            .qsound_research_observation()
            .ok_or_else(|| "CPS-1 QSound research bus lost its shared RAM device".to_owned())?;
        Ok(Cps1QSoundResearchFrameSummary {
            frame: self.frame,
            main_cpu_pc: self.cpu.pc(),
            audio_cpu_pc: self.audio_cpu.pc(),
            main_cpu_executed_cycles,
            total_main_cpu_cycles: self.total_main_cpu_cycles,
            audio_executed_t_states: audio_summary.executed_t_states,
            audio_steps: audio_summary.steps,
            audio_instructions: audio_summary.instructions,
            audio_interrupt_edges: audio_summary.interrupt_edges_scheduled,
            audio_interrupts_accepted: audio_summary.interrupts_accepted,
            qsound_commands: audio_summary.qsound_commands,
            total_qsound_commands: self.audio_cpu.total_qsound_commands(),
            qsound_dsp_ready: self.audio_cpu.qsound_dsp_ready(),
            qram,
        })
    }

    fn advance_audio_slice(
        &mut self,
        mut t_states: u32,
        phase: &mut u64,
        summary: &mut Cps1QSoundAudioCpuSliceSummary,
    ) -> Result<(), String> {
        if !self.qsound_output_connected() {
            return accumulate_audio_slice(
                summary,
                self.audio_cpu.run_research_t_states(t_states)?,
            );
        }

        // A command deasserts READY until the DSP ticks. Waiting until video
        // frame end strands the Z80 in its polling loop, so Slam Masters reads
        // an uninitialized Q-RAM table. Stop at every DSP sample boundary.
        while t_states != 0 {
            let until_tick = (DSP_PERIOD - *phase).div_ceil(DSP_CLOCK) as u32;
            let budget = t_states.min(until_tick);
            let slice = self.audio_cpu.run_research_t_states(budget)?;
            accumulate_audio_slice(summary, slice)?;
            t_states -= budget;
            *phase += u64::from(budget) * DSP_CLOCK;
            if *phase >= DSP_PERIOD {
                *phase -= DSP_PERIOD;
                let mut sample = [[0; 2]; 1];
                self.audio_cpu.render_qsound_samples(&mut sample)?;
                self.frame_audio.push(sample[0]);
            }
        }
        Ok(())
    }

    fn process_raster_scanline(&mut self, scanline: u32, render_frame: bool) {
        if scanline == 16 {
            self.cpu.bus_mut().set_vblank(false);
        }
        if scanline == VBLANK_START_SCANLINE {
            // QSound CPS-1 uses the same complete-frame-before-OBJ-latch presentation order as
            // the ordinary CPS-1 board. This isolated runtime has no verified raster/partial
            // display capability.
            let framebuffer = render_frame.then_some(&mut self.framebuffer[..]);
            self.cpu.bus_mut().finish_video_frame(framebuffer);
            self.cpu.bus_mut().set_vblank(true);
            self.cpu.request_vblank_irq();
        }
    }
}

fn require_reviewed_qsound_layout(layout_id: &str) -> Result<(), String> {
    // Keep the facade's exact Kabuki selection and the D-board admission in
    // lockstep. Both constructors also validate the layout's hardware profile.
    match crate::qsound_kabuki_key_for_layout(layout_id) {
        Some(_) => Ok(()),
        None => Err(format!(
            "CPS-1 QSound research runtime has no reviewed board map for layout {layout_id}"
        )),
    }
}

fn accumulate_audio_slice(
    total: &mut Cps1QSoundAudioCpuSliceSummary,
    slice: Cps1QSoundAudioCpuSliceSummary,
) -> Result<(), String> {
    total.scheduled_t_states = total
        .scheduled_t_states
        .checked_add(slice.scheduled_t_states)
        .ok_or_else(|| "CPS-1 QSound research audio schedule overflow".to_owned())?;
    total.executed_t_states = total
        .executed_t_states
        .checked_add(slice.executed_t_states)
        .ok_or_else(|| "CPS-1 QSound research audio T-state overflow".to_owned())?;
    total.steps = total
        .steps
        .checked_add(slice.steps)
        .ok_or_else(|| "CPS-1 QSound research audio step overflow".to_owned())?;
    total.instructions = total
        .instructions
        .checked_add(slice.instructions)
        .ok_or_else(|| "CPS-1 QSound research audio instruction overflow".to_owned())?;
    total.interrupt_edges_scheduled = total
        .interrupt_edges_scheduled
        .checked_add(slice.interrupt_edges_scheduled)
        .ok_or_else(|| "CPS-1 QSound research audio IRQ edge overflow".to_owned())?;
    total.interrupts_accepted = total
        .interrupts_accepted
        .checked_add(slice.interrupts_accepted)
        .ok_or_else(|| "CPS-1 QSound research accepted-interrupt overflow".to_owned())?;
    total.qsound_commands = total
        .qsound_commands
        .checked_add(slice.qsound_commands)
        .ok_or_else(|| "CPS-1 QSound research command counter overflow".to_owned())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qsound_clocks_during_execution_and_replays_the_fractional_frame() -> Result<(), String> {
        // Zero-filled Z80 media and a synthetic zero key decode to a NOP stream.
        let mut runtime = Cps1QSoundResearchRuntime::from_verified_cartridge_with_firmware(
            Arc::clone(rom_free_qsound_runtime().cartridge()),
            Cps1QSoundKabukiKey::new(
                [0; crate::research::cps1_qsound::CPS1_QSOUND_KABUKI_KEY_BYTES],
            ),
            Cps2QSoundProgram::Builtin,
        )?;
        assert!(!runtime.audio_cpu.qsound_dsp_ready());
        // The D board generates exactly 5240 sample pairs per 13 video frames.
        for _ in 1..=12 {
            let run = runtime.run_frame_without_presentation(CpsFrameInput::default())?;
            assert!(run.qsound_dsp_ready);
            assert_eq!(runtime.frame_audio.len(), 403);
        }
        let checkpoint = runtime.save_state()?;
        let mut prediction = runtime.clone();
        let expected = runtime.run_frame(CpsFrameInput::default())?;
        assert_eq!(
            prediction.run_frame_without_presentation(CpsFrameInput::default())?,
            expected
        );
        let after = runtime.save_state()?;
        assert_eq!(runtime.frame_audio.len(), 404);
        let mut output = [[0; 2]; 404];
        runtime.render_qsound_samples(&mut output[..120])?;
        runtime.render_qsound_samples(&mut output[120..])?;
        assert!(runtime.frame_audio.is_empty());
        assert!(runtime.save_state()? == after, "PCM drain clocked the DSP");
        // The diagnostic Q-RAM counters keep accumulating across a restore.
        // Compare the serialized machine state and exact samples on replay.
        runtime.load_state(&checkpoint)?;
        assert!(
            runtime.save_state()? == checkpoint,
            "restore changed the checkpoint"
        );
        runtime.run_frame_without_presentation(CpsFrameInput::default())?;
        assert_eq!(runtime.frame_audio, output);
        assert!(
            runtime.save_state()? == after,
            "replay changed the board state"
        );
        Ok(())
    }

    #[test]
    #[ignore = "Set LUNET_SLAMMASTU_ZIP to a verified local slammastu.zip"]
    fn slammastu_leaves_reset_without_entering_the_exception_monitor() -> Result<(), String> {
        let path = std::env::var_os("LUNET_SLAMMASTU_ZIP").ok_or("LUNET_SLAMMASTU_ZIP required")?;
        let cartridge = CpsCartridge::from_zip_with_layout(Path::new(&path), "slammastu")?;
        let key = crate::qsound_kabuki_key_for_layout("slammastu").unwrap();
        let mut runtime = Cps1QSoundResearchRuntime::from_verified_cartridge_with_firmware(
            cartridge,
            key,
            Cps2QSoundProgram::Builtin,
        )?;
        let mut first_visible = None;
        let mut audible_pairs = 0;
        let mut last_pc = runtime.main_cpu_pc();
        let mut phase = 0_u64;
        let divisor = 8_000_000 * u64::from(lgemu_cps2::CPS2_QSOUND_OUTPUT_CLOCK_DIVISOR);
        for frame in 1..=1800 {
            let checkpoint = matches!(frame, 109 | 1200)
                .then(|| runtime.save_state())
                .transpose()?;
            let run = runtime.run_frame(CpsFrameInput::default())?;
            if let Some(checkpoint) = checkpoint {
                let audio = runtime.frame_audio.clone();
                let pixels = runtime.framebuffer.clone();
                let state = runtime.save_state()?;
                runtime.load_state(&checkpoint)?;
                runtime.run_frame(CpsFrameInput::default())?;
                assert!(
                    runtime.framebuffer() == pixels,
                    "video diverged at frame {frame}"
                );
                assert!(
                    runtime.frame_audio == audio,
                    "DSP output diverged at frame {frame}"
                );
                assert!(
                    runtime.save_state()? == state,
                    "machine diverged at frame {frame}"
                );
            }
            phase += 512 * 262 * u64::from(lgemu_cps2::CPS2_QSOUND_OUTPUT_CLOCK_HZ);
            let samples = (phase / divisor) as usize;
            assert_eq!(runtime.frame_audio.len(), samples);
            audible_pairs += runtime
                .frame_audio
                .iter()
                .filter(|pair| **pair != [0; 2])
                .count();
            runtime.render_qsound_samples(&mut vec![[0; 2]; samples])?;
            phase %= divisor;
            let pc = runtime.main_cpu_pc() & 0xff_ffff;
            if frame == 109 || frame % 600 == 0 {
                println!(
                    "slammastu frame {frame} PC {pc:#x} Z80 {:#x}, total commands {}",
                    run.audio_cpu_pc, run.total_qsound_commands
                );
            }
            // This revision's exception monitor stores a reason code in work
            // RAM and waits for operator input. CPU clocks alone keep advancing.
            if (0x184..0x20a).contains(&pc) {
                let bus = runtime.cpu.bus();
                let reason = bus.read32(0xfff008);
                if (0x4d8..=0x568).contains(&reason) {
                    return Err(format!(
                        "frame {frame} PC {last_pc:#x} -> {pc:#x}, monitor {reason:#x}, \
                         saved words {:04x} {:04x} {:04x} {:04x}, A7 {:08x}, first visible {first_visible:?}",
                        bus.read16(0xfff000),
                        bus.read16(0xfff002),
                        bus.read16(0xfff004),
                        bus.read16(0xfff006),
                        bus.read32(0xfff048)
                    ));
                }
            }
            if frame >= 109
                && first_visible.is_none()
                && runtime
                    .framebuffer()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|pixel| pixel[..3] != runtime.framebuffer()[..3])
            {
                first_visible = Some(frame);
            }
            last_pc = pc;
        }
        println!(
            "slammastu first visible frame {first_visible:?}, last PC {last_pc:#x}, nonzero pairs {audible_pairs}"
        );
        assert!(audible_pairs != 0, "slammastu produced silent audio");
        assert!(
            first_visible.is_some(),
            "slammastu never published a nonuniform image after startup"
        );
        Ok(())
    }

    #[test]
    fn reviewed_qsound_regions_share_the_parent_audio_board_only_for_exact_sets() {
        use crate::research::cps1_qsound::Cps1QSoundKabukiViews;
        use crate::romdb::{CpsLayout, RomRegion, layout_by_id, registered_layouts};
        use std::collections::BTreeSet;

        let regions = [
            ("dinoa", "dino"),
            ("dinoj", "dino"),
            ("dinou", "dino"),
            ("wofu", "wof"),
            ("punisherh", "punisher"),
            ("slammastu", "slammast"),
        ];
        let mut expected =
            BTreeSet::from(["dino", "wof", "wofch", "punisher", "slammast", "mbombrd"]);
        expected.extend(regions.map(|(id, _)| id));
        let actual: BTreeSet<_> = registered_layouts()
            .iter()
            .filter(|set| require_reviewed_qsound_layout(set.id).is_ok())
            .map(|set| set.id)
            .collect();
        assert_eq!(actual, expected);
        for rejected in ["dinoj2", "dino_bootleg", "wofux", "WOFU", "sf2"] {
            assert!(require_reviewed_qsound_layout(rejected).is_err());
            assert!(crate::qsound_kabuki_key_for_layout(rejected).is_none());
        }

        let audio_roms = |set: &CpsLayout| {
            set.files
                .iter()
                .filter(|file| {
                    file.loads.iter().any(|load| {
                        matches!(load.region, RomRegion::AudioCpu | RomRegion::QSoundSamples)
                    })
                })
                .copied()
                .collect::<Vec<_>>()
        };
        let test_rom: Vec<_> = (0..0x8000).map(|i| (i * 37 + 11) as u8).collect();
        let decode = |id| {
            let key = crate::qsound_kabuki_key_for_layout(id).expect("reviewed set");
            Cps1QSoundKabukiViews::decode(&test_rom, &key).unwrap()
        };
        for (region, parent) in regions {
            let set = layout_by_id(region).unwrap();
            let base = layout_by_id(parent).unwrap();
            assert_eq!(set.parent, Some(parent));
            assert_eq!(set.runtime_profile, base.runtime_profile, "{region}");
            let audio = audio_roms(set);
            assert!(!audio.is_empty());
            assert_eq!(audio, audio_roms(base), "{region}");
            assert!(decode(region) == decode(parent), "{region} Kabuki views");
        }
    }

    #[test]
    fn qsound_clock_geometry_matches_the_8mhz_pixel_timing_domain() {
        assert_eq!(CPS1_QSOUND_MAIN_CPU_CYCLES_PER_SCANLINE, 768);
        assert_eq!(CPS1_QSOUND_MAIN_CPU_CYCLES_PER_FRAME, 201_216);
        assert_eq!(
            CPS1_QSOUND_AUDIO_CPU_T_STATES_PER_FRAME, 134_144,
            "the 8 MHz audio CPU must share the exact CPS frame duration"
        );
        assert_eq!(
            crate::FRAME_WIDTH * crate::FRAME_HEIGHT * 4,
            FRAME_BUFFER_LEN
        );
    }

    fn rom_free_qsound_runtime() -> Cps1QSoundResearchRuntime {
        let mut cartridge =
            crate::CpsCartridge::from_program_bytes(&[0; 32]).expect("program image");
        cartridge.layout_id = Some("dino".to_owned());
        cartridge.z80_rom = std::sync::Arc::from(vec![0u8; 0x28_000]);
        cartridge.qsound_samples = std::sync::Arc::from(vec![0u8; 0x20_0000]);
        let key =
            crate::qsound_kabuki_key_for_layout("dino").expect("dino has a reviewed Kabuki key");
        Cps1QSoundResearchRuntime::from_verified_cartridge(cartridge, key)
            .expect("synthetic dino-sized QSound media is constructible")
    }

    #[test]
    fn public_dip_switch_api_updates_qsound_standard_high_byte_ports() {
        let mut runtime = rom_free_qsound_runtime();
        assert_eq!(runtime.dip_switches(), [0xff; 3]);
        assert_eq!(runtime.cpu.bus().read16(0x80001a), 0xffff);
        assert_eq!(runtime.cpu.bus().read16(0x80001c), 0xffff);
        assert_eq!(runtime.cpu.bus().read16(0x80001e), 0xffff);

        runtime.set_dip_switches([0x12, 0x34, 0x56]);
        assert_eq!(runtime.dip_switches(), [0x12, 0x34, 0x56]);
        assert_eq!(runtime.cpu.bus().read16(0x80001a), 0x12ff);
        assert_eq!(runtime.cpu.bus().read16(0x80001c), 0x34ff);
        assert_eq!(runtime.cpu.bus().read16(0x80001e), 0x56ff);
    }
}
