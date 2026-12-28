//! Bounded CPS-2 main-CPU execution probe.
//!
//! This module proves reset, input, frame scheduling, and VBlank IRQ plumbing for an explicitly
//! reviewed program image. The qndream and mvsc research profiles can publish source-bound raster
//! frames; other media keep the opaque placeholder. Neither path is a playable CPS-2 machine; QSound
//! lives in main_audio_probe.rs (the labels below describe only this main-CPU probe).

#[path = "runtime_state.rs"]
pub(crate) mod state;

use crate::bus::{
    Cps2Bus, Cps2BusAccessDiagnostics, Cps2InputPorts, Cps2QSoundSharedRam,
    Cps2ResearchExceptionVectorViewFacts, Cps2ResearchInstructionFetchTargetFacts,
};
use crate::input::{Cps2ExecutionProbeInput, Cps2InputLayout};
use crate::main_cpu::Cps2MainCpu;
use crate::raster::{
    CPS2_MAIN_CPU_CYCLES_PER_SCANLINE, CPS2_SCANLINES_PER_FRAME, CPS2_VBLANK_SCANLINE,
};
use crate::regions::{Cps2BoardMedia, Cps2ProgramProtection};
pub use crate::timing::{CPS2_MAIN_CPU_CYCLES_PER_FRAME, CPS2_MAIN_CPU_HZ};
use crate::video::{
    CPS2_FRAME_HEIGHT, CPS2_FRAMEBUFFER_BYTES, CPS2_OBJECT_RAM_BYTES, CPS2_VISIBLE_Y_START,
    Cps2NormalizedGraphics, Cps2ResearchVideoFrameReport, Cps2ResearchVideoFrameState,
    Cps2ResearchVideoProfile, Cps2ResearchVideoRenderer, Cps2ResearchVideoViews,
    Cps2ResearchVideoWiring, verified_research_video_wiring,
};
use std::sync::Arc;

pub const CPS2_EXECUTION_PROBE_CONTRACT_ID: &str = "langameos.cps2.execution-probe.v2";
pub const CPS2_EXECUTION_PROBE_CHECKPOINT_CONTRACT_ID: &str =
    "langameos.cps2.execution-probe-checkpoint.v1";
pub const CPS2_EXECUTION_PROBE_OUTPUT_LABEL: &str =
    "CPS-2 execution probe placeholder; board graphics and QSound are not implemented";
pub const CPS2_RESEARCH_GUEST_FRAMEBUFFER_OUTPUT_LABEL: &str =
    "CPS-2 source-bound research guest framebuffer; QSound output is not connected";
pub const CPS2_EXECUTION_PROBE_WIDTH: usize = 384;
pub const CPS2_EXECUTION_PROBE_HEIGHT: usize = 224;
pub const CPS2_EXECUTION_PROBE_RGBA_BYTES: usize =
    CPS2_EXECUTION_PROBE_WIDTH * CPS2_EXECUTION_PROBE_HEIGHT * 4;

const CPS2_VBLANK_IRQ_LEVEL: u8 = 2;
const CPS2_RASTER_IRQ_LEVEL: u8 = 4;
const CPS2_COMBINED_VBLANK_RASTER_IRQ_LEVEL: u8 = 6;
const CPS2_TRAP0_EXCEPTION_VECTOR: u8 = 32;
#[cfg(test)]
const CPS2_IRQ2_VECTOR: usize = (24 + CPS2_VBLANK_IRQ_LEVEL as usize) * 4;
#[cfg(test)]
const CPS2_IRQ4_VECTOR: usize = (24 + CPS2_RASTER_IRQ_LEVEL as usize) * 4;
#[cfg(test)]
const CPS2_IRQ6_VECTOR: usize = (24 + CPS2_COMBINED_VBLANK_RASTER_IRQ_LEVEL as usize) * 4;
pub const CPS2_EXECUTION_PROBE_MAX_CYCLES_PER_FRAME: u32 = 270_000;
pub const CPS2_EXECUTION_PROBE_MAX_INSTRUCTIONS_PER_FRAME: u32 = 50_000;

/// Host-facing probe output: an opaque placeholder by default, or a labeled research framebuffer
/// when the selected media has an explicitly bound video profile.
#[derive(Clone, Copy, Debug)]
pub struct Cps2ExecutionProbeOutput<'a> {
    pub label: &'static str,
    pub width: usize,
    pub height: usize,
    pub rgba: &'a [u8],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps2ExecutionProbeSummary {
    pub frame: u64,
    pub pc: u32,
    pub scheduled_cycles: u32,
    pub executed_cycles: u32,
    pub total_executed_cycles: u64,
    pub instructions: u32,
    pub total_instructions: u64,
    pub vblank_irq2_accepted: bool,
    pub stopped: bool,
}

/// Mid-frame hook used by the coupled main/audio probe to catch the Z80 and
/// QSound up to the current 68000 board time after a shared-RAM write, a Z80
/// reset-line change, or a completed scanline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Cps2MainCpuAudioSyncPoint {
    #[allow(dead_code)]
    pub scanline: u16,
    pub main_cycles_in_frame: u32,
    pub reset_asserted: bool,
    pub qsound_ram_written: bool,
    pub scanline_complete: bool,
}

/// Shared by the CPU slices on either side of a raster interrupt.
struct FrameProgress {
    executed_cycles: u32,
    instructions: u32,
    audio_reset: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2ExecutionProbeLifecycle {
    ResetApplied,
    FrameBoundary,
    Stopped,
    TerminalFault,
}

impl Cps2ExecutionProbeSummary {
    pub fn summary_line(&self) -> String {
        format!(
            "cps2_execution_probe frame={} pc={:#010x} cycles={}/{} total_cycles={} instructions={} total_instructions={} irq2_accepted={} stopped={}",
            self.frame,
            self.pc,
            self.executed_cycles,
            self.scheduled_cycles,
            self.total_executed_cycles,
            self.instructions,
            self.total_instructions,
            self.vblank_irq2_accepted,
            self.stopped
        )
    }
}

/// Whether a frame composes its video output.
///
/// [`Cps2FramePresentation::Skip`] keeps every CPU, raster-IRQ, object-buffer and latch step of
/// the frame and only leaves the rendered pixels (and the per-frame render report) untouched.
/// Rollback re-simulation uses it for corrected frames that are never presented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cps2FramePresentation {
    Compose,
    Skip,
}

/// Main-CPU-only lifecycle probe. Its name and output API intentionally cannot imply playability.
#[derive(Debug)]
pub struct Cps2ExecutionProbe {
    selected_set_id: String,
    media_identity_sha256: [u8; 32],
    cpu: Cps2MainCpu,
    input_layout: Cps2InputLayout,
    frame: u64,
    total_executed_cycles: u64,
    total_instructions: u64,
    total_raster_irq4_events: u64,
    cycle_debt: u32,
    fault_reason: Option<String>,
    execution_probe_rgba: Vec<u8>,
    video: Option<Cps2ExecutionProbeVideo>,
    extra_players: crate::input::Cps2ExtraPlayersInput,
}

// Spelled out so `clone_from` reuses the framebuffer allocations of a rollback checkpoint; the
// exhaustive destructuring keeps both in step with the field list.
impl Clone for Cps2ExecutionProbe {
    fn clone(&self) -> Self {
        Self {
            selected_set_id: self.selected_set_id.clone(),
            media_identity_sha256: self.media_identity_sha256,
            cpu: self.cpu.clone(),
            input_layout: self.input_layout,
            frame: self.frame,
            total_executed_cycles: self.total_executed_cycles,
            total_instructions: self.total_instructions,
            total_raster_irq4_events: self.total_raster_irq4_events,
            cycle_debt: self.cycle_debt,
            fault_reason: self.fault_reason.clone(),
            execution_probe_rgba: self.execution_probe_rgba.clone(),
            video: self.video.clone(),
            extra_players: self.extra_players,
        }
    }

    fn clone_from(&mut self, source: &Self) {
        let Self {
            selected_set_id,
            media_identity_sha256,
            cpu,
            input_layout,
            frame,
            total_executed_cycles,
            total_instructions,
            total_raster_irq4_events,
            cycle_debt,
            fault_reason,
            execution_probe_rgba,
            video,
            extra_players,
        } = self;
        selected_set_id.clone_from(&source.selected_set_id);
        *media_identity_sha256 = source.media_identity_sha256;
        cpu.clone_from(&source.cpu);
        *input_layout = source.input_layout;
        *frame = source.frame;
        *total_executed_cycles = source.total_executed_cycles;
        *total_instructions = source.total_instructions;
        *total_raster_irq4_events = source.total_raster_irq4_events;
        *cycle_debt = source.cycle_debt;
        fault_reason.clone_from(&source.fault_reason);
        execution_probe_rgba.clone_from(&source.execution_probe_rgba);
        video.clone_from(&source.video);
        *extra_players = source.extra_players;
    }
}

/// Opaque, in-memory checkpoint of the bounded research probe. It is useful
/// for deterministic fixture replay, but is not a portable or versioned CPS-2
/// save state and cannot satisfy the product state gate.
#[derive(Clone)]
pub struct Cps2ExecutionProbeCheckpoint {
    probe: Cps2ExecutionProbe,
}

#[derive(Debug)]
struct Cps2ExecutionProbeVideo {
    graphics: Arc<Cps2NormalizedGraphics>,
    wiring: Cps2ResearchVideoWiring,
    renderer: Cps2ResearchVideoRenderer,
    active_object_bank: usize,
    latched_output: [u8; 12],
    buffered_objects: Vec<u8>,
    partial_frame: Vec<u8>,
    next_uncommitted_visible_scanline: usize,
    partial_report: Cps2ResearchVideoFrameReport,
    partial_scroll_layer_mask: u8,
    last_report: Option<Cps2ResearchVideoFrameReport>,
}

// Spelled out so `clone_from` reuses the framebuffer allocations of a rollback checkpoint; the
// exhaustive destructuring keeps both in step with the field list.
impl Clone for Cps2ExecutionProbeVideo {
    fn clone(&self) -> Self {
        Self {
            graphics: self.graphics.clone(),
            wiring: self.wiring.clone(),
            renderer: self.renderer.clone(),
            active_object_bank: self.active_object_bank,
            latched_output: self.latched_output,
            buffered_objects: self.buffered_objects.clone(),
            partial_frame: self.partial_frame.clone(),
            next_uncommitted_visible_scanline: self.next_uncommitted_visible_scanline,
            partial_report: self.partial_report,
            partial_scroll_layer_mask: self.partial_scroll_layer_mask,
            last_report: self.last_report,
        }
    }

    fn clone_from(&mut self, source: &Self) {
        let Self {
            graphics,
            wiring,
            renderer,
            active_object_bank,
            latched_output,
            buffered_objects,
            partial_frame,
            next_uncommitted_visible_scanline,
            partial_report,
            partial_scroll_layer_mask,
            last_report,
        } = self;
        graphics.clone_from(&source.graphics);
        wiring.clone_from(&source.wiring);
        renderer.clone_from(&source.renderer);
        *active_object_bank = source.active_object_bank;
        *latched_output = source.latched_output;
        buffered_objects.clone_from(&source.buffered_objects);
        partial_frame.clone_from(&source.partial_frame);
        *next_uncommitted_visible_scanline = source.next_uncommitted_visible_scanline;
        *partial_report = source.partial_report;
        *partial_scroll_layer_mask = source.partial_scroll_layer_mask;
        *last_report = source.last_report;
    }
}

impl Cps2ExecutionProbeVideo {
    fn for_media(media: &Cps2BoardMedia) -> Result<Option<Self>, String> {
        let profile = match media.selected_set_id.as_str() {
            "ddtod" => Cps2ResearchVideoProfile::Ddtod,
            "1944" => Cps2ResearchVideoProfile::NineteenFortyFour,
            "19xx" => Cps2ResearchVideoProfile::NineteenXx,
            "spf2t" => Cps2ResearchVideoProfile::Spf2t,
            "qndream" => Cps2ResearchVideoProfile::Qndream,
            "mvsc" => Cps2ResearchVideoProfile::Mvsc,
            "ssf2" => Cps2ResearchVideoProfile::Ssf2,
            _ => Cps2ResearchVideoProfile::CommonCps2,
        };
        if media.graphics.is_empty() {
            return Ok(None);
        }

        let graphics = Cps2NormalizedGraphics::from_assembled(media.graphics.as_ref().to_vec())
            .map_err(|error| format!("failed to normalize CPS-2 graphics: {error}"))?;
        let wiring = verified_research_video_wiring(profile)
            .map_err(|error| format!("failed to select CPS-2 video wiring: {error}"))?;
        Ok(Some(Self {
            graphics: Arc::new(graphics),
            wiring,
            renderer: Cps2ResearchVideoRenderer::new(),
            active_object_bank: 0,
            latched_output: [0; 12],
            buffered_objects: vec![0; CPS2_OBJECT_RAM_BYTES],
            partial_frame: vec![0; CPS2_FRAMEBUFFER_BYTES],
            next_uncommitted_visible_scanline: 0,
            partial_report: Cps2ResearchVideoFrameReport::default(),
            partial_scroll_layer_mask: 0,
            last_report: None,
        }))
    }

    fn commit_through_raw_vpos(
        &mut self,
        bus: &Cps2Bus,
        raw_vpos: u16,
        presentation: Cps2FramePresentation,
    ) -> Result<(), String> {
        let raw_vpos = usize::from(raw_vpos);
        if raw_vpos < CPS2_VISIBLE_Y_START
            || self.next_uncommitted_visible_scanline >= CPS2_FRAME_HEIGHT
        {
            return Ok(());
        }

        let end_visible_scanline = (raw_vpos - CPS2_VISIBLE_Y_START)
            .min(CPS2_FRAME_HEIGHT - 1)
            .saturating_add(1);
        self.commit_visible_scanlines(bus, end_visible_scanline, presentation)
    }

    fn finish_visible_frame_then_latch(
        &mut self,
        bus: &Cps2Bus,
        framebuffer: &mut [u8],
        presentation: Cps2FramePresentation,
    ) -> Result<(), String> {
        self.commit_visible_scanlines(bus, CPS2_FRAME_HEIGHT, presentation)?;
        if presentation == Cps2FramePresentation::Compose {
            framebuffer.copy_from_slice(&self.partial_frame);
            self.last_report = Some(self.partial_report);
        }

        self.next_uncommitted_visible_scanline = 0;
        self.partial_report = Cps2ResearchVideoFrameReport::default();
        self.partial_scroll_layer_mask = 0;
        self.active_object_bank = bus.object_ram_bank();
        self.latched_output.copy_from_slice(bus.output_registers());
        self.buffered_objects
            .copy_from_slice(bus.selected_object_ram());
        Ok(())
    }

    fn commit_visible_scanlines(
        &mut self,
        bus: &Cps2Bus,
        end_visible_scanline: usize,
        presentation: Cps2FramePresentation,
    ) -> Result<(), String> {
        if end_visible_scanline <= self.next_uncommitted_visible_scanline {
            return Ok(());
        }
        debug_assert!(end_visible_scanline <= CPS2_FRAME_HEIGHT);
        if presentation == Cps2FramePresentation::Skip {
            // The line cursor is raster timing, not presentation: it advances either way.
            self.next_uncommitted_visible_scanline = end_visible_scanline;
            return Ok(());
        }

        let frame = Cps2ResearchVideoFrameState::new(
            self.active_object_bank,
            &self.latched_output,
            &self.buffered_objects,
        )
        .map_err(|error| format!("failed to construct CPS-2 video frame state: {error}"))?;
        let views = Cps2ResearchVideoViews::new(
            self.graphics.as_bytes(),
            bus.cps_a_registers(),
            bus.cps_b_registers(),
            bus.gfx_ram(),
            bus.palette_ram(),
            frame,
        )
        .map_err(|error| format!("failed to construct CPS-2 video views: {error}"))?;
        let report = self
            .renderer
            .render_visible_scanlines(
                &views,
                &self.wiring,
                self.next_uncommitted_visible_scanline..end_visible_scanline,
                &mut self.partial_frame,
            )
            .map_err(|error| format!("failed to render CPS-2 frame: {error}"))?;
        self.partial_report.active_object_bank = report.frame.active_object_bank;
        self.partial_scroll_layer_mask |= report.scroll_layer_mask;
        self.partial_report.scroll_layers_rendered =
            self.partial_scroll_layer_mask.count_ones() as u8;
        self.partial_report.object_entries_considered = self
            .partial_report
            .object_entries_considered
            .max(report.frame.object_entries_considered);
        self.partial_report.opaque_scroll_pixels = self
            .partial_report
            .opaque_scroll_pixels
            .saturating_add(report.frame.opaque_scroll_pixels);
        self.partial_report.opaque_object_pixels = self
            .partial_report
            .opaque_object_pixels
            .saturating_add(report.frame.opaque_object_pixels);
        self.partial_report.priority_blocked_object_pixels = self
            .partial_report
            .priority_blocked_object_pixels
            .saturating_add(report.frame.priority_blocked_object_pixels);
        self.next_uncommitted_visible_scanline = end_visible_scanline;
        Ok(())
    }
}

impl std::fmt::Debug for Cps2ExecutionProbeCheckpoint {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Cps2ExecutionProbeCheckpoint")
            .field("contract_id", &CPS2_EXECUTION_PROBE_CHECKPOINT_CONTRACT_ID)
            .field("selected_set_id", &self.probe.selected_set_id)
            .field("media_identity_sha256", &self.probe.media_identity_sha256)
            .field("frame", &self.probe.frame)
            .finish_non_exhaustive()
    }
}

impl Cps2ExecutionProbe {
    pub(crate) fn rebind_qsound_ram(&mut self, ram: Cps2QSoundSharedRam) {
        self.cpu.bus_mut().rebind_qsound_ram(ram);
    }
    pub fn new(media: &Cps2BoardMedia) -> Result<Self, String> {
        Self::new_with_input_layout(media, Cps2InputLayout::TwoPlayerSixButtons)
    }

    /// Constructs a bounded probe with the selected cabinet's explicit input
    /// wiring. This remains a research-probe constructor, not a launch route.
    pub fn new_with_input_layout(
        media: &Cps2BoardMedia,
        input_layout: Cps2InputLayout,
    ) -> Result<Self, String> {
        Self::new_with_input_layout_and_qsound_shared(
            media,
            input_layout,
            Cps2QSoundSharedRam::new(),
        )
    }

    pub(crate) fn new_with_input_layout_and_qsound_shared(
        media: &Cps2BoardMedia,
        input_layout: Cps2InputLayout,
        qsound_shared: Cps2QSoundSharedRam,
    ) -> Result<Self, String> {
        if media.program_protection != Cps2ProgramProtection::PlaintextOpcodes {
            return Err(
                "CPS-2 encrypted opcode execution is unavailable: an explicitly reviewed plaintext opcode image is required"
                    .to_owned(),
            );
        }
        let program_opcodes = media.main_cpu_opcodes.as_ref().ok_or_else(|| {
            "CPS-2 plaintext media is missing its reviewed opcode view".to_owned()
        })?;
        validate_reset_vectors(program_opcodes)?;

        let program_data = Arc::clone(&media.main_cpu_data);
        let program_opcodes = Arc::clone(program_opcodes);
        let mut bus =
            Cps2Bus::new_with_qsound_shared(program_data, program_opcodes, qsound_shared)?;
        bus.configure_paddle_mux(input_layout.uses_paddle_dials());
        bus.configure_spinner_mux(input_layout.uses_spinner_dials());
        let cpu = Cps2MainCpu::new(bus);
        let video = Cps2ExecutionProbeVideo::for_media(media)?;

        let mut execution_probe_rgba = vec![0; CPS2_EXECUTION_PROBE_RGBA_BYTES];
        for alpha in execution_probe_rgba.iter_mut().skip(3).step_by(4) {
            *alpha = 0xff;
        }

        Ok(Self {
            selected_set_id: media.selected_set_id.clone(),
            media_identity_sha256: media.identity_sha256,
            cpu,
            input_layout,
            frame: 0,
            total_executed_cycles: 0,
            total_instructions: 0,
            total_raster_irq4_events: 0,
            cycle_debt: 0,
            fault_reason: None,
            execution_probe_rgba,
            video,
            extra_players: crate::input::Cps2ExtraPlayersInput::default(),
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

    pub const fn pc(&self) -> u32 {
        self.cpu.pc()
    }

    /// Current MC68000 status register for bounded execution diagnostics.
    pub const fn status_register(&self) -> u16 {
        self.cpu.status_register()
    }

    pub const fn total_executed_cycles(&self) -> u64 {
        self.total_executed_cycles
    }

    pub const fn total_instructions(&self) -> u64 {
        self.total_instructions
    }

    pub const fn total_raster_irq4_events(&self) -> u64 {
        self.total_raster_irq4_events
    }

    pub const fn input_ports(&self) -> Cps2InputPorts {
        self.cpu.bus().input_ports()
    }

    pub const fn input_layout(&self) -> Cps2InputLayout {
        self.input_layout
    }

    /// Samples the board-owned Z80 reset line. Coupled research scheduling
    /// decides when that sampled signal is observed by the audio CPU.
    pub(crate) const fn audio_cpu_reset_asserted(&self) -> bool {
        self.cpu.bus().audio_cpu_reset_asserted()
    }

    pub fn access_diagnostics(&self) -> Cps2BusAccessDiagnostics {
        self.cpu.bus().access_diagnostics()
    }

    #[cfg(test)]
    pub(crate) fn apply_research_cps_a_power_on_defaults(&mut self) {
        self.cpu.bus_mut().apply_research_cps_a_power_on_defaults();
    }

    pub fn last_video_report(&self) -> Option<Cps2ResearchVideoFrameReport> {
        self.video.as_ref().and_then(|video| video.last_report)
    }

    /// Returns non-sensitive facts about the data and opcode views for the
    /// fixed `TRAP #0` exception vector.
    ///
    /// This research-only snapshot does not expose vector contents, ROM bytes,
    /// or a target address. It does not change the 68000 exception data-view
    /// transfer, choose an alternate view, or retry execution.
    pub fn trap0_exception_vector_view_facts(
        &self,
    ) -> Result<Cps2ResearchExceptionVectorViewFacts, String> {
        self.cpu
            .bus()
            .research_exception_vector_view_facts(CPS2_TRAP0_EXCEPTION_VECTOR)
            .map_err(|error| format!("CPS-2 TRAP #0 research vector diagnostic failed: {error}"))
    }

    /// Returns redacted facts about the next opcode fetch after the most
    /// recently fetched instruction.
    ///
    /// When the retained context is a completed control transfer, these facts
    /// describe its target without exposing that target address, an opcode, or
    /// program bytes. This diagnostic neither chooses another bus view nor
    /// retries a failed fetch, masks alignment, or emulates an address-error
    /// exception.
    pub fn last_instruction_next_fetch_target_facts(
        &self,
    ) -> Option<Cps2ResearchInstructionFetchTargetFacts> {
        self.cpu.last_instruction().map(|trace| {
            self.cpu
                .bus()
                .research_instruction_fetch_target_facts(trace.next_fetch_target)
        })
    }

    pub const fn pending_irq_mask(&self) -> u8 {
        self.cpu.pending_irq_mask()
    }

    pub fn lifecycle(&self) -> Cps2ExecutionProbeLifecycle {
        if self.fault_reason.is_some() {
            Cps2ExecutionProbeLifecycle::TerminalFault
        } else if self.bus_is_stopped() {
            Cps2ExecutionProbeLifecycle::Stopped
        } else if self.frame == 0 {
            Cps2ExecutionProbeLifecycle::ResetApplied
        } else {
            Cps2ExecutionProbeLifecycle::FrameBoundary
        }
    }

    pub fn checkpoint(&self) -> Result<Cps2ExecutionProbeCheckpoint, String> {
        if let Some(reason) = self.fault_reason() {
            return Err(format!(
                "cannot checkpoint a terminally faulted CPS-2 execution probe: {reason}"
            ));
        }
        Ok(Cps2ExecutionProbeCheckpoint {
            probe: self.clone(),
        })
    }

    pub fn restore_checkpoint(
        &mut self,
        checkpoint: &Cps2ExecutionProbeCheckpoint,
    ) -> Result<(), String> {
        if self.selected_set_id != checkpoint.probe.selected_set_id
            || self.media_identity_sha256 != checkpoint.probe.media_identity_sha256
        {
            return Err(
                "CPS-2 execution-probe checkpoint belongs to different admitted media".to_owned(),
            );
        }
        *self = checkpoint.probe.clone();
        Ok(())
    }

    /// Returns the terminal execution fault, if a frame failed after touching machine state.
    /// A faulted probe cannot execute another frame because its in-frame mutations were not
    /// committed as a valid frame boundary.
    pub fn fault_reason(&self) -> Option<&str> {
        self.fault_reason.as_deref()
    }

    /// Latches player 3/4 controls for subsequent frames on three- and four-player cabinets.
    /// Two-player layouts ignore them.
    pub fn set_extra_player_input(&mut self, extra: crate::input::Cps2ExtraPlayersInput) {
        self.extra_players = extra;
    }

    pub(crate) fn eeprom_nvram(&self) -> [u8; crate::eeprom::CPS2_EEPROM_NVRAM_BYTES] {
        self.cpu.bus().eeprom_nvram()
    }

    pub(crate) fn load_eeprom_nvram(
        &mut self,
        bytes: &[u8; crate::eeprom::CPS2_EEPROM_NVRAM_BYTES],
    ) {
        self.cpu.bus_mut().load_eeprom_nvram(bytes);
    }

    pub fn output(&self) -> Cps2ExecutionProbeOutput<'_> {
        Cps2ExecutionProbeOutput {
            label: if self.last_video_report().is_some() {
                CPS2_RESEARCH_GUEST_FRAMEBUFFER_OUTPUT_LABEL
            } else {
                CPS2_EXECUTION_PROBE_OUTPUT_LABEL
            },
            width: CPS2_EXECUTION_PROBE_WIDTH,
            height: CPS2_EXECUTION_PROBE_HEIGHT,
            rgba: &self.execution_probe_rgba,
        }
    }

    pub fn run_frame(
        &mut self,
        input: Cps2ExecutionProbeInput,
    ) -> Result<Cps2ExecutionProbeSummary, String> {
        self.run_frame_with_presentation(input, Cps2FramePresentation::Compose)
    }

    /// [`Self::run_frame`] with an explicit presentation choice; see [`Cps2FramePresentation`].
    pub fn run_frame_with_presentation(
        &mut self,
        input: Cps2ExecutionProbeInput,
        presentation: Cps2FramePresentation,
    ) -> Result<Cps2ExecutionProbeSummary, String> {
        if let Some(reason) = self.fault_reason() {
            return Err(format!(
                "CPS-2 execution probe is in a terminal fault state: {reason}"
            ));
        }

        match self.run_frame_inner(input, presentation, None) {
            Ok(summary) => Ok(summary),
            Err(error) => {
                self.fault_reason = Some(error.clone());
                Err(error)
            }
        }
    }

    /// [`Self::run_frame_with_presentation`] plus mid-instruction / scanline
    /// hooks for the coupled audio probe. Public frame entry points stay on
    /// the hook-free path.
    pub(crate) fn run_frame_with_presentation_and_audio_sync(
        &mut self,
        input: Cps2ExecutionProbeInput,
        presentation: Cps2FramePresentation,
        mut on_sync: impl FnMut(Cps2MainCpuAudioSyncPoint) -> Result<(), String>,
    ) -> Result<Cps2ExecutionProbeSummary, String> {
        if let Some(reason) = self.fault_reason() {
            return Err(format!(
                "CPS-2 execution probe is in a terminal fault state: {reason}"
            ));
        }

        match self.run_frame_inner(input, presentation, Some(&mut on_sync)) {
            Ok(summary) => Ok(summary),
            Err(error) => {
                self.fault_reason = Some(error.clone());
                Err(error)
            }
        }
    }

    fn run_frame_inner(
        &mut self,
        input: Cps2ExecutionProbeInput,
        presentation: Cps2FramePresentation,
        mut on_sync: Option<&mut dyn FnMut(Cps2MainCpuAudioSyncPoint) -> Result<(), String>>,
    ) -> Result<Cps2ExecutionProbeSummary, String> {
        let next_frame = self
            .frame
            .checked_add(1)
            .ok_or_else(|| "CPS-2 execution-probe frame counter overflow".to_owned())?;
        let scheduled_cycles = CPS2_MAIN_CPU_CYCLES_PER_FRAME;
        self.total_executed_cycles
            .checked_add(u64::from(CPS2_EXECUTION_PROBE_MAX_CYCLES_PER_FRAME))
            .ok_or_else(|| "CPS-2 execution-probe cycle counter overflow".to_owned())?;
        self.total_instructions
            .checked_add(u64::from(CPS2_EXECUTION_PROBE_MAX_INSTRUCTIONS_PER_FRAME))
            .ok_or_else(|| "CPS-2 execution-probe instruction counter overflow".to_owned())?;

        let input_ports = input
            .to_input_ports_with_layout_and_extra_players(self.input_layout, self.extra_players);
        let paddle_positions = input.paddle_positions();
        let bus = self.cpu.bus_mut();
        bus.set_input_ports(input_ports);
        bus.set_paddle_positions(paddle_positions);
        let mut progress = FrameProgress {
            executed_cycles: 0,
            instructions: 0,
            audio_reset: self.cpu.bus().audio_cpu_reset_asserted(),
        };
        let mut vblank_irq2_accepted = false;
        for scanline in 0..CPS2_SCANLINES_PER_FRAME {
            let events = self.cpu.bus_mut().begin_scanline(scanline);
            let combined_vblank_raster_irq =
                events.vblank_irq2 && events.raster_irq4_delay_cycles == Some(0);
            if events.vblank_irq2 {
                debug_assert_eq!(scanline, CPS2_VBLANK_SCANLINE);
                if let Some(video) = self.video.as_mut() {
                    video.finish_visible_frame_then_latch(
                        self.cpu.bus(),
                        &mut self.execution_probe_rgba,
                        presentation,
                    )?;
                }
                if !combined_vblank_raster_irq {
                    vblank_irq2_accepted = self
                        .cpu
                        .deliver_autovector(CPS2_VBLANK_IRQ_LEVEL)
                        .map_err(|error| {
                            format!("CPS-2 execution probe failed to deliver VBlank IRQ2: {error}")
                        })?;
                }
            }

            let raster_irq_cycle = events
                .raster_irq4_delay_cycles
                .unwrap_or(CPS2_MAIN_CPU_CYCLES_PER_SCANLINE);
            self.run_cpu_slice(
                next_frame,
                scanline,
                0,
                raster_irq_cycle,
                &mut progress,
                &mut on_sync,
            )?;
            if let Some(delay_cycles) = events.raster_irq4_delay_cycles {
                if scanline < CPS2_VBLANK_SCANLINE
                    && let Some(video) = self.video.as_mut()
                {
                    video.commit_through_raw_vpos(self.cpu.bus(), scanline, presentation)?;
                }
                self.total_raster_irq4_events = self
                    .total_raster_irq4_events
                    .checked_add(1)
                    .ok_or_else(|| "CPS-2 raster IRQ4 event counter overflow".to_owned())?;
                let interrupt_level = if combined_vblank_raster_irq {
                    CPS2_COMBINED_VBLANK_RASTER_IRQ_LEVEL
                } else {
                    CPS2_RASTER_IRQ_LEVEL
                };
                let accepted = self
                    .cpu
                    .deliver_autovector(interrupt_level)
                    .map_err(|error| {
                        format!(
                            "CPS-2 execution probe failed to deliver raster IRQ{interrupt_level}: {error}"
                        )
                    })?;
                if combined_vblank_raster_irq {
                    vblank_irq2_accepted = accepted;
                }
                self.run_cpu_slice(
                    next_frame,
                    scanline,
                    delay_cycles,
                    CPS2_MAIN_CPU_CYCLES_PER_SCANLINE - delay_cycles,
                    &mut progress,
                    &mut on_sync,
                )?;
            }
            if let Some(on_sync) = on_sync.as_mut() {
                on_sync(Cps2MainCpuAudioSyncPoint {
                    scanline,
                    main_cycles_in_frame: u32::from(scanline)
                        .checked_add(1)
                        .and_then(|line| {
                            line.checked_mul(CPS2_MAIN_CPU_CYCLES_PER_SCANLINE)
                        })
                        .ok_or_else(|| {
                            "CPS-2 execution-probe scanline cycle overflow".to_owned()
                        })?,
                    reset_asserted: self.cpu.bus().audio_cpu_reset_asserted(),
                    qsound_ram_written: false,
                    scanline_complete: true,
                })?;
            }
        }

        let FrameProgress {
            executed_cycles,
            instructions,
            ..
        } = progress;
        self.frame = next_frame;
        self.total_executed_cycles += u64::from(executed_cycles);
        self.total_instructions += u64::from(instructions);

        Ok(Cps2ExecutionProbeSummary {
            frame: self.frame,
            pc: self.cpu.pc(),
            scheduled_cycles,
            executed_cycles,
            total_executed_cycles: self.total_executed_cycles,
            instructions,
            total_instructions: self.total_instructions,
            vblank_irq2_accepted,
            stopped: self.bus_is_stopped(),
        })
    }

    fn run_cpu_slice(
        &mut self,
        next_frame: u64,
        scanline: u16,
        start_cycle: u32,
        scheduled_cycles: u32,
        progress: &mut FrameProgress,
        on_sync: &mut Option<&mut dyn FnMut(Cps2MainCpuAudioSyncPoint) -> Result<(), String>>,
    ) -> Result<(), String> {
        self.cpu
            .bus_mut()
            .set_main_cpu_cycle_in_scanline(start_cycle);
        if self.cycle_debt >= scheduled_cycles {
            self.cycle_debt -= scheduled_cycles;
            self.cpu
                .bus_mut()
                .set_main_cpu_cycle_in_scanline(start_cycle + scheduled_cycles);
            self.cpu.bus_mut().advance_main_cpu_cycles(scheduled_cycles);
            return Ok(());
        }

        let execution_target = scheduled_cycles - self.cycle_debt;
        self.cycle_debt = 0;
        let mut executed_cycles = 0_u32;
        let mut write_generation = self.cpu.bus().qsound_shared_write_generation();
        while executed_cycles < execution_target && !self.bus_is_stopped() {
            if progress.instructions >= CPS2_EXECUTION_PROBE_MAX_INSTRUCTIONS_PER_FRAME {
                return Err(format!(
                    "CPS-2 execution probe exceeded {} instructions in frame {}",
                    CPS2_EXECUTION_PROBE_MAX_INSTRUCTIONS_PER_FRAME, next_frame
                ));
            }
            self.cpu.bus_mut().set_main_cpu_cycle_in_scanline(
                start_cycle + executed_cycles.min(scheduled_cycles),
            );
            let instruction_pc = self.cpu.pc();
            let step = self.cpu.step().map_err(|error| {
                let fault_pc = self
                    .cpu
                    .terminal_fault_program_counter()
                    .unwrap_or(instruction_pc);
                let last_instruction = self.cpu.last_instruction().map(|trace| {
                    format!(
                        "; last completed instruction PC {:#010x}, next fetch target {:#010x}",
                        trace.program_counter, trace.next_fetch_target
                    )
                });
                format!(
                    "CPS-2 execution probe failed at frame {next_frame}, scanline {scanline}, PC {fault_pc:#010x}: {error}{}",
                    last_instruction.unwrap_or_default(),
                )
            })?;
            executed_cycles = executed_cycles
                .checked_add(step.cycles)
                .ok_or_else(|| "CPS-2 execution-probe slice cycle overflow".to_owned())?;
            progress.executed_cycles = progress
                .executed_cycles
                .checked_add(step.cycles)
                .ok_or_else(|| "CPS-2 execution-probe frame cycle overflow".to_owned())?;
            if progress.executed_cycles > CPS2_EXECUTION_PROBE_MAX_CYCLES_PER_FRAME {
                return Err(format!(
                    "CPS-2 execution probe exceeded its {}-cycle frame bound",
                    CPS2_EXECUTION_PROBE_MAX_CYCLES_PER_FRAME
                ));
            }
            if step.instruction_executed {
                progress.instructions += 1;
            }
            if let Some(on_sync) = on_sync.as_mut() {
                let qsound_ram_written = self.cpu.bus().qsound_shared_write_generation()
                    != write_generation;
                let reset_asserted = self.cpu.bus().audio_cpu_reset_asserted();
                if qsound_ram_written || reset_asserted != progress.audio_reset {
                    let cycle_in_scanline = start_cycle
                        .checked_add(executed_cycles.min(scheduled_cycles))
                        .ok_or_else(|| {
                            "CPS-2 execution-probe slice cycle overflow".to_owned()
                        })?;
                    let main_cycles_in_frame = u32::from(scanline)
                        .checked_mul(CPS2_MAIN_CPU_CYCLES_PER_SCANLINE)
                        .and_then(|base| base.checked_add(cycle_in_scanline))
                        .ok_or_else(|| {
                            "CPS-2 execution-probe frame cycle overflow".to_owned()
                        })?;
                    on_sync(Cps2MainCpuAudioSyncPoint {
                        scanline,
                        main_cycles_in_frame,
                        reset_asserted,
                        qsound_ram_written,
                        scanline_complete: false,
                    })?;
                    progress.audio_reset = reset_asserted;
                }
                write_generation = self.cpu.bus().qsound_shared_write_generation();
            }
        }

        if !self.bus_is_stopped() {
            self.cycle_debt = executed_cycles.saturating_sub(execution_target);
        }
        self.cpu
            .bus_mut()
            .set_main_cpu_cycle_in_scanline(start_cycle + scheduled_cycles);
        self.cpu.bus_mut().advance_main_cpu_cycles(scheduled_cycles);
        Ok(())
    }

    fn bus_is_stopped(&self) -> bool {
        self.cpu.is_stopped()
    }
}

fn validate_reset_vectors(program_opcodes: &[u8]) -> Result<(), String> {
    // MAME's 68000 reset path fetches these words through its opcode space.
    // Do not invent a universal CPS-2 VBlank vector here: that is scheduler
    // and board configuration work, not a prerequisite for preparing a
    // set-specific opcode view.
    let reset_sp = read_vector(program_opcodes, 0, "reset SSP opcode-view")?;
    let reset_pc = read_vector(program_opcodes, 4, "reset PC opcode-view")?;

    // A 68000 reset loads SSP before it fetches the first instruction, but it
    // does not push a frame. The reset code may establish a board-local stack
    // before it enables interrupts or performs a call, so mapping the initial
    // value to the current work-RAM aperture is not a valid construction-time
    // requirement. Keep only the CPU's architectural alignment invariant;
    // any later stack access still follows the ordinary board-bus diagnostics.
    validate_program_vector(program_opcodes, reset_pc, "reset PC")?;
    if reset_sp & 1 != 0 {
        return Err(format!(
            "CPS-2 reset SSP {reset_sp:#010x} is not word aligned"
        ));
    }
    Ok(())
}

fn read_vector(program: &[u8], offset: usize, label: &str) -> Result<u32, String> {
    let bytes: [u8; 4] = program
        .get(offset..offset.saturating_add(4))
        .ok_or_else(|| format!("CPS-2 program is missing its {label} vector"))?
        .try_into()
        .map_err(|_| format!("CPS-2 program has a truncated {label} vector"))?;
    Ok(u32::from_be_bytes(bytes))
}

fn validate_program_vector(program: &[u8], address: u32, label: &str) -> Result<(), String> {
    let address_index = usize::try_from(address)
        .map_err(|_| format!("CPS-2 {label} vector does not fit the host address space"))?;
    if address == 0 || address & 1 != 0 || address_index >= program.len() {
        return Err(format!(
            "CPS-2 {label} vector {address:#010x} is not an aligned address in the program image"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::{
        Cps2ResearchExceptionVectorTargetFacts, Cps2ResearchInstructionFetchTargetFacts,
    };
    use crate::input::Cps2ExecutionProbePlayerInput;
    use crate::{
        Cps2ContentManifest, Cps2Media, mvsc_research_board_manifest,
        qndream_research_board_manifest, ssf2_research_board_manifest,
    };
    use sha2::{Digest, Sha256};
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs::File;
    use std::io::{BufReader, Read};
    use std::path::Path;

    fn board_media(
        program_protection: Cps2ProgramProtection,
        instruction: [u8; 4],
    ) -> Cps2BoardMedia {
        let mut program = vec![0xff; 0x400];
        program[0..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
        program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        program[CPS2_IRQ2_VECTOR..CPS2_IRQ2_VECTOR + 4]
            .copy_from_slice(&0x0000_0200_u32.to_be_bytes());
        program[0x100..0x104].copy_from_slice(&instruction);
        program[0x200..0x202].copy_from_slice(&[0x60, 0xfe]); // BRA.S $200
        let main_cpu_data: Arc<[u8]> = program.into();
        let main_cpu_opcodes = (program_protection == Cps2ProgramProtection::PlaintextOpcodes)
            .then(|| Arc::clone(&main_cpu_data));
        Cps2BoardMedia {
            selected_set_id: "probe".to_owned(),
            program_protection,
            main_cpu_data,
            main_cpu_opcodes,
            graphics: Arc::from([]),
            audio_cpu: Arc::from([]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0x5a; 32],
        }
    }

    #[test]
    fn encrypted_programs_fail_closed_before_cpu_construction() {
        let mut media = board_media(Cps2ProgramProtection::EncryptedOpcodes, [0x60, 0xfe, 0, 0]);
        assert!(media.main_cpu_opcodes.is_none());
        // Even a manually supplied raw-data alias cannot bypass the protection declaration.
        media.main_cpu_opcodes = Some(Arc::clone(&media.main_cpu_data));

        let error = Cps2ExecutionProbe::new(&media).unwrap_err();

        assert!(error.contains("encrypted opcode execution is unavailable"));
        assert!(error.contains("plaintext opcode image"));
    }

    #[test]
    fn plaintext_program_without_reviewed_opcode_view_fails_closed() {
        let mut media = board_media(Cps2ProgramProtection::PlaintextOpcodes, [0x60, 0xfe, 0, 0]);
        media.main_cpu_opcodes = None;

        let error = Cps2ExecutionProbe::new(&media).unwrap_err();

        assert!(error.contains("missing its reviewed opcode view"));
    }

    #[test]
    fn reset_vectors_and_bounded_loop_advance_the_probe() {
        let media = board_media(Cps2ProgramProtection::PlaintextOpcodes, [0x60, 0xfe, 0, 0]);
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();

        assert_eq!(probe.pc(), 0x100);
        let summary = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();

        assert_eq!(summary.frame, 1);
        assert_eq!(summary.pc, 0x100);
        assert_eq!(summary.scheduled_cycles, CPS2_MAIN_CPU_CYCLES_PER_FRAME);
        assert!(summary.executed_cycles <= CPS2_EXECUTION_PROBE_MAX_CYCLES_PER_FRAME);
        assert!(summary.instructions <= CPS2_EXECUTION_PROBE_MAX_INSTRUCTIONS_PER_FRAME);
        assert!(summary.executed_cycles >= summary.scheduled_cycles);
        assert_eq!(
            summary.total_executed_cycles,
            u64::from(summary.executed_cycles)
        );
        assert_eq!(summary.total_instructions, u64::from(summary.instructions));
        assert!(!summary.vblank_irq2_accepted);
        assert_eq!(probe.pending_irq_mask(), 1 << (CPS2_VBLANK_IRQ_LEVEL - 1));
    }

    #[test]
    fn r68k_fetches_opcodes_but_reads_rom_operands_from_the_data_view() {
        let mut data = vec![0xff; 0x400];
        data[0..4].copy_from_slice(&0x1111_1111_u32.to_be_bytes());
        data[4..8].copy_from_slice(&0x2222_2222_u32.to_be_bytes());
        data[0x120..0x122].copy_from_slice(&0x1234_u16.to_be_bytes());

        let mut opcodes = vec![0xff; 0x400];
        opcodes[0..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
        opcodes[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        opcodes[0x100..0x10a].copy_from_slice(&[
            0x30, 0x39, 0x00, 0x00, 0x01, 0x20, // MOVE.W ($00000120).L,D0
            0x4e, 0x72, 0x27, 0x00, // STOP #$2700
        ]);
        opcodes[0x120..0x122].copy_from_slice(&0xabcd_u16.to_be_bytes());
        let media = Cps2BoardMedia {
            selected_set_id: "r68k-dual-view-probe".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: data.into(),
            main_cpu_opcodes: Some(opcodes.into()),
            graphics: Arc::from([]),
            audio_cpu: Arc::from([]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0x2a; 32],
        };
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();

        assert_eq!(probe.pc(), 0x100);
        let summary = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();

        assert!(summary.stopped);
        assert_eq!(probe.cpu.data_register(0), Some(0x1234));
    }

    #[test]
    fn in_memory_checkpoint_replays_a_fixture_frame_deterministically() {
        let media = board_media(
            Cps2ProgramProtection::PlaintextOpcodes,
            [0x52, 0x40, 0x60, 0xfc], // ADDQ.W #1,D0; BRA.S $100
        );
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();
        assert_eq!(probe.lifecycle(), Cps2ExecutionProbeLifecycle::ResetApplied);
        let checkpoint = probe.checkpoint().unwrap();
        let input = Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                button_1: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        };

        let first = probe.run_frame(input).unwrap();
        assert_eq!(first.scheduled_cycles, CPS2_MAIN_CPU_CYCLES_PER_FRAME);
        let first_ports = probe.input_ports();
        let first_status = probe.status_register();
        let first_d0 = probe.cpu.data_register(0);
        let first_pending_irq = probe.pending_irq_mask();
        assert_eq!(
            probe.lifecycle(),
            Cps2ExecutionProbeLifecycle::FrameBoundary
        );
        probe.restore_checkpoint(&checkpoint).unwrap();
        assert_eq!(probe.frame(), 0);
        assert_eq!(probe.cpu.data_register(0), Some(0));
        assert_eq!(probe.pending_irq_mask(), 0);
        let second = probe.run_frame(input).unwrap();

        assert_eq!(first, second);
        assert_eq!(second.scheduled_cycles, CPS2_MAIN_CPU_CYCLES_PER_FRAME);
        assert_eq!(first_ports, probe.input_ports());
        assert_eq!(first_status, probe.status_register());
        assert_eq!(first_d0, probe.cpu.data_register(0));
        assert_eq!(first_pending_irq, probe.pending_irq_mask());
    }

    #[test]
    fn r68k_guest_reads_latched_input_through_the_data_bus() {
        let media = board_media(
            Cps2ProgramProtection::PlaintextOpcodes,
            [0x30, 0x39, 0x00, 0x80],
        );
        let mut program = media.main_cpu_opcodes.as_ref().unwrap().to_vec();
        program[0x100..0x10a].copy_from_slice(&[
            0x30, 0x39, 0x00, 0x80, 0x40, 0x00, // MOVE.W ($00804000).L,D0
            0x4e, 0x72, 0x27, 0x00, // STOP #$2700
        ]);
        let media = Cps2BoardMedia {
            main_cpu_opcodes: Some(program.into()),
            ..media
        };
        let input = Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                button_1: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        };
        let expected = input.to_input_ports().input0;
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();

        let summary = probe.run_frame(input).unwrap();

        assert!(summary.stopped);
        assert_eq!(probe.cpu.data_register(0), Some(u32::from(expected)));
        assert_eq!(probe.access_diagnostics().input0_read_count, 2);
    }

    #[test]
    fn stop_is_woken_at_vblank_scanline_and_executes_the_remaining_frame_slice() {
        let media = board_media(
            Cps2ProgramProtection::PlaintextOpcodes,
            [0x4e, 0x72, 0x20, 0x00], // STOP #$2000
        );
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();

        let summary = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();

        assert!(summary.instructions > 1);
        assert!(summary.executed_cycles > 4);
        assert!(summary.vblank_irq2_accepted);
        assert!(!summary.stopped);
        assert_eq!(summary.pc, 0x200);
        assert_eq!(probe.pending_irq_mask(), 0);
    }

    #[test]
    fn guest_programmed_cps_b_counter_delivers_irq4_at_its_scanline_slice() {
        let mut program = vec![0xff; 0x500];
        program[0..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
        program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        program[CPS2_IRQ2_VECTOR..CPS2_IRQ2_VECTOR + 4]
            .copy_from_slice(&0x0000_0200_u32.to_be_bytes());
        program[CPS2_IRQ4_VECTOR..CPS2_IRQ4_VECTOR + 4]
            .copy_from_slice(&0x0000_0300_u32.to_be_bytes());
        program[0x100..0x11c].copy_from_slice(&[
            0x46, 0xfc, 0x20, 0x00, // MOVE.W #$2000,SR
            0x33, 0xfc, 0x00, 0x06, 0x00, 0x80, 0x01, 0x4e, // horizontal delay = 3
            0x33, 0xfc, 0x80, 0x02, 0x00, 0x80, 0x01, 0x50, // counter 0 = 2
            0x60, 0xfe, // BRA.S to itself
            0x4e, 0x71, 0x4e, 0x71, 0x4e, 0x71, // bounded padding
        ]);
        program[0x200..0x206].copy_from_slice(&[
            0x52, 0x42, // ADDQ.W #1,D2
            0x4e, 0x73, // RTE
            0x4e, 0x71,
        ]);
        program[0x300..0x306].copy_from_slice(&[
            0x52, 0x44, // ADDQ.W #1,D4
            0x4e, 0x73, // RTE
            0x4e, 0x71,
        ]);
        let program: Arc<[u8]> = program.into();
        let media = Cps2BoardMedia {
            selected_set_id: "raster-irq-fixture".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: Arc::clone(&program),
            main_cpu_opcodes: Some(program),
            graphics: Arc::from([]),
            audio_cpu: Arc::from([]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0x42; 32],
        };
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();

        let summary = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();

        assert!(summary.vblank_irq2_accepted);
        assert_eq!(probe.total_raster_irq4_events(), 1);
        assert_eq!(probe.cpu.data_register(2), Some(1));
        assert_eq!(probe.cpu.data_register(4), Some(1));
        assert_eq!(probe.pending_irq_mask(), 0);
        assert_eq!(summary.scheduled_cycles, CPS2_MAIN_CPU_CYCLES_PER_FRAME);
    }

    #[test]
    fn raster_irq_partial_frame_keeps_pre_and_post_irq_video_state_and_checkpoints() {
        const IRQ_RAW_VPOS: u16 = 100;
        const IRQ_VISIBLE_SCANLINE: usize =
            IRQ_RAW_VPOS as usize - crate::video::CPS2_VISIBLE_Y_START;

        let mut program = vec![0xff; 0x500];
        program[0..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
        program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        program[CPS2_IRQ2_VECTOR..CPS2_IRQ2_VECTOR + 4]
            .copy_from_slice(&0x0000_0200_u32.to_be_bytes());
        program[CPS2_IRQ4_VECTOR..CPS2_IRQ4_VECTOR + 4]
            .copy_from_slice(&0x0000_0300_u32.to_be_bytes());
        program[0x100..0x106].copy_from_slice(&[
            0x46, 0xfc, 0x20, 0x00, // MOVE.W #$2000,SR
            0x60, 0xfe, // BRA.S to itself
        ]);
        program[0x200..0x202].copy_from_slice(&[0x4e, 0x73]); // RTE
        program[0x300..0x31a].copy_from_slice(&[
            0x33, 0xfc, 0xf0, 0x0f, 0x00, 0x90, 0x00, 0x20, // palette 1 = blue
            0x33, 0xfc, 0x00, 0x00, 0x00, 0x80, 0x01, 0x0a, // copy palette page
            0x33, 0xfc, 0x00, 0x08, 0x00, 0x80, 0x01, 0x0c, // scroll 1 by one tile
            0x4e, 0x73, // RTE
        ]);
        let program: Arc<[u8]> = program.into();
        let media = Cps2BoardMedia {
            selected_set_id: "qndream".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: Arc::clone(&program),
            main_cpu_opcodes: Some(program),
            graphics: vec![0; crate::video::CPS2_GRAPHICS_BANK_BYTES * 5].into(),
            audio_cpu: Arc::from([]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0x46; 32],
        };
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();
        probe.video.as_mut().unwrap().buffered_objects[2..4]
            .copy_from_slice(&0x8000_u16.to_be_bytes());

        {
            let bus = probe.cpu.bus_mut();
            let mut write_word = |address: u32, value: u16| {
                let [high, low] = value.to_be_bytes();
                bus.write_data8(address, high);
                bus.write_data8(address + 1, low);
            };

            // Scroll 1 map at graphics RAM +0x4000. Adjacent columns select
            // palette groups 0 and 1, so an eight-pixel scroll is observable
            // even though the synthetic graphics decode to pen zero.
            for row in 0..64usize {
                for column in 0..64usize {
                    let map_index = (row & 0x1f) + ((column & 0x3f) << 5) + ((row & 0x20) << 6);
                    let attribute = if column & 1 == 0 { 0 } else { 1 };
                    write_word(0x0090_4002 + (map_index * 4) as u32, attribute);
                }
            }
            write_word(0x0090_0000, 0xff00); // palette group 0, pen 0 = red
            write_word(0x0090_0020, 0xf0f0); // palette group 1, pen 0 = green
            write_word(0x0080_0102, 0x0040); // Scroll 1 map base
            write_word(0x0080_010c, 0x0000); // Scroll 1 X
            write_word(0x0080_0166, 0x0042); // Scroll 1 first and enabled
            write_word(0x0080_0170, 0x0002); // palette page 1 enabled
            write_word(0x0080_010a, 0x0000); // copy enabled palette page
            write_word(0x0080_014e, 0x0000); // raster IRQ horizontal delay
            write_word(0x0080_0150, 0x8000 | IRQ_RAW_VPOS); // arm raw VPOS
        }

        let checkpoint = probe.checkpoint().unwrap();
        let first_summary = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        let first_report = probe.last_video_report();
        let first_frame = probe.output().rgba.to_vec();
        let pixel = |frame: &[u8], x: usize, y: usize| -> [u8; 4] {
            let offset = (y * CPS2_EXECUTION_PROBE_WIDTH + x) * 4;
            frame[offset..offset + 4].try_into().unwrap()
        };

        assert_eq!(
            pixel(&first_frame, 0, IRQ_VISIBLE_SCANLINE),
            [255, 0, 0, 255]
        );
        assert_eq!(
            pixel(&first_frame, 8, IRQ_VISIBLE_SCANLINE),
            [0, 255, 0, 255]
        );
        assert_eq!(
            pixel(&first_frame, 0, IRQ_VISIBLE_SCANLINE + 1),
            [0, 0, 255, 255]
        );
        assert_eq!(
            pixel(&first_frame, 8, IRQ_VISIBLE_SCANLINE + 1),
            [255, 0, 0, 255]
        );
        assert_eq!(probe.total_raster_irq4_events(), 1);
        assert_eq!(first_report.unwrap().scroll_layers_rendered, 1);
        assert_eq!(
            first_report.unwrap().opaque_scroll_pixels,
            (CPS2_EXECUTION_PROBE_WIDTH * CPS2_EXECUTION_PROBE_HEIGHT) as u64
        );

        probe.restore_checkpoint(&checkpoint).unwrap();
        let replay_summary = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        assert_eq!(replay_summary, first_summary);
        assert_eq!(probe.last_video_report(), first_report);
        assert_eq!(probe.output().rgba, first_frame);
        assert_eq!(probe.total_raster_irq4_events(), 1);
    }

    #[test]
    fn terminal_fault_after_raster_commit_does_not_publish_a_partial_frame() {
        let mut program = vec![0xff; 0x500];
        program[0..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
        program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        program[CPS2_IRQ2_VECTOR..CPS2_IRQ2_VECTOR + 4]
            .copy_from_slice(&0x0000_0200_u32.to_be_bytes());
        program[CPS2_IRQ4_VECTOR..CPS2_IRQ4_VECTOR + 4]
            .copy_from_slice(&0x0000_0300_u32.to_be_bytes());
        program[0x100..0x106].copy_from_slice(&[
            0x46, 0xfc, 0x20, 0x00, // MOVE.W #$2000,SR
            0x60, 0xfe, // BRA.S to itself
        ]);
        program[0x200..0x202].copy_from_slice(&[0x4e, 0x73]); // RTE
        program[0x300..0x302].copy_from_slice(&[0xa0, 0x00]); // unsupported Line-A opcode
        let program: Arc<[u8]> = program.into();
        let media = Cps2BoardMedia {
            selected_set_id: "qndream".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: Arc::clone(&program),
            main_cpu_opcodes: Some(program),
            graphics: vec![0; crate::video::CPS2_GRAPHICS_BANK_BYTES].into(),
            audio_cpu: Arc::from([]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0x47; 32],
        };
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();
        probe.video.as_mut().unwrap().buffered_objects[2..4]
            .copy_from_slice(&0x8000_u16.to_be_bytes());
        probe.cpu.bus_mut().write_data8(0x0080_014e, 0);
        probe.cpu.bus_mut().write_data8(0x0080_014f, 0);
        probe.cpu.bus_mut().write_data8(0x0080_0150, 0x80);
        probe.cpu.bus_mut().write_data8(0x0080_0151, 100);
        let output_before = probe.output().rgba.to_vec();

        let first_error = probe
            .run_frame(Cps2ExecutionProbeInput::default())
            .unwrap_err();
        assert!(
            first_error.contains("frame 1, scanline 100"),
            "{first_error}"
        );
        assert_eq!(
            probe
                .video
                .as_ref()
                .unwrap()
                .next_uncommitted_visible_scanline,
            85
        );
        assert_eq!(probe.output().rgba, output_before);
        assert_eq!(probe.last_video_report(), None);

        let staging_after_fault = probe.video.as_ref().unwrap().partial_frame.clone();
        let second_error = probe
            .run_frame(Cps2ExecutionProbeInput::default())
            .unwrap_err();
        assert!(second_error.contains("terminal fault state"));
        assert_eq!(probe.output().rgba, output_before);
        assert_eq!(
            probe.video.as_ref().unwrap().partial_frame,
            staging_after_fault
        );
    }

    #[test]
    fn raster_irq4_at_vblank_start_combines_with_irq2_as_irq6() {
        let mut program = vec![0xff; 0x500];
        program[0..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
        program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        program[CPS2_IRQ2_VECTOR..CPS2_IRQ2_VECTOR + 4]
            .copy_from_slice(&0x0000_0220_u32.to_be_bytes());
        program[CPS2_IRQ4_VECTOR..CPS2_IRQ4_VECTOR + 4]
            .copy_from_slice(&0x0000_0240_u32.to_be_bytes());
        program[CPS2_IRQ6_VECTOR..CPS2_IRQ6_VECTOR + 4]
            .copy_from_slice(&0x0000_0260_u32.to_be_bytes());
        program[0x100..0x11c].copy_from_slice(&[
            0x46, 0xfc, 0x20, 0x00, // MOVE.W #$2000,SR
            0x33, 0xfc, 0x00, 0x00, 0x00, 0x80, 0x01, 0x4e, // horizontal delay = 0
            0x33, 0xfc, 0x80, 0xf0, 0x00, 0x80, 0x01, 0x50, // counter 0 = 240
            0x60, 0xfe, // BRA.S to itself
            0x4e, 0x71, 0x4e, 0x71, 0x4e, 0x71, // bounded padding
        ]);
        program[0x220..0x226].copy_from_slice(&[
            0x52, 0x42, // ADDQ.W #1,D2
            0x4e, 0x73, // RTE
            0x4e, 0x71,
        ]);
        program[0x240..0x246].copy_from_slice(&[
            0x52, 0x44, // ADDQ.W #1,D4
            0x4e, 0x73, // RTE
            0x4e, 0x71,
        ]);
        program[0x260..0x266].copy_from_slice(&[
            0x52, 0x46, // ADDQ.W #1,D6
            0x4e, 0x73, // RTE
            0x4e, 0x71,
        ]);
        let program: Arc<[u8]> = program.into();
        let media = Cps2BoardMedia {
            selected_set_id: "combined-vblank-raster-irq-fixture".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: Arc::clone(&program),
            main_cpu_opcodes: Some(program),
            graphics: Arc::from([]),
            audio_cpu: Arc::from([]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0x45; 32],
        };
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();

        let summary = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();

        assert!(summary.vblank_irq2_accepted);
        assert_eq!(probe.total_raster_irq4_events(), 1);
        assert_eq!(probe.cpu.data_register(2), Some(0));
        assert_eq!(probe.cpu.data_register(4), Some(0));
        assert_eq!(probe.cpu.data_register(6), Some(1));
        assert_eq!(probe.pending_irq_mask(), 0);
    }

    #[test]
    fn guest_program_observes_cps_custom_multiply_and_non_echoing_read_ports() {
        let mut program = vec![0xff; 0x400];
        program[0..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
        program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        program[0x100..0x134].copy_from_slice(&[
            0x33, 0xfc, 0xff, 0xff, 0x00, 0x80, 0x01, 0x40, // factor 1
            0x33, 0xfc, 0x80, 0x01, 0x00, 0x80, 0x01, 0x42, // factor 2
            0x30, 0x39, 0x00, 0x80, 0x01, 0x44, // low result -> D0
            0x32, 0x39, 0x00, 0x80, 0x01, 0x46, // high result -> D1
            0x34, 0x39, 0x00, 0x80, 0x01, 0x40, // factor port read -> D2
            0x33, 0xfc, 0x12, 0x34, 0x00, 0x80, 0x01, 0x00, // CPS-A write
            0x36, 0x39, 0x00, 0x80, 0x01, 0x00, // CPS-A read -> D3
            0x4e, 0x72, 0x27, 0x00, // STOP #$2700
        ]);
        let program: Arc<[u8]> = program.into();
        let media = Cps2BoardMedia {
            selected_set_id: "cps-b-multiply-fixture".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: Arc::clone(&program),
            main_cpu_opcodes: Some(program),
            graphics: Arc::from([]),
            audio_cpu: Arc::from([]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0x43; 32],
        };
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();

        let summary = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();

        assert!(summary.stopped);
        assert_eq!(probe.cpu.data_register(0), Some(0x0000_7fff));
        assert_eq!(probe.cpu.data_register(1), Some(0x0000_8000));
        assert_eq!(probe.cpu.data_register(2), Some(0x0000_ffff));
        assert_eq!(probe.cpu.data_register(3), Some(0x0000_ffff));
        assert_eq!(probe.access_diagnostics().unmapped_read_count, 0);
        assert_eq!(probe.access_diagnostics().unmapped_write_count, 0);
    }

    #[test]
    fn guest_unselected_board_accesses_are_nonfatal_and_diagnosed() {
        let mut program = vec![0xff; 0x400];
        program[0..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
        program[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        program[0x100..0x130].copy_from_slice(&[
            0x13, 0xfc, 0x00, 0x12, 0x00, 0x50, 0x00, 0x00, // MOVE.B immediate
            0x33, 0xfc, 0x34, 0x56, 0x00, 0x50, 0x00, 0x10, // MOVE.W immediate
            0x23, 0xfc, 0x78, 0x9a, 0xbc, 0xde, 0x00, 0x50, 0x00, 0x20, // MOVE.L immediate
            0x10, 0x39, 0x00, 0x50, 0x00, 0x00, // MOVE.B open bus -> D0
            0x32, 0x39, 0x00, 0x50, 0x00, 0x10, // MOVE.W open bus -> D1
            0x24, 0x39, 0x00, 0x50, 0x00, 0x20, // MOVE.L open bus -> D2
            0x4e, 0x72, 0x27, 0x00, // STOP #$2700
        ]);
        let program: Arc<[u8]> = program.into();
        let media = Cps2BoardMedia {
            selected_set_id: "unselected-board-bus-fixture".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: Arc::clone(&program),
            main_cpu_opcodes: Some(program),
            graphics: Arc::from([]),
            audio_cpu: Arc::from([]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0x44; 32],
        };
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();

        let summary = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();

        assert!(summary.stopped);
        assert_eq!(probe.fault_reason(), None);
        assert_eq!(probe.cpu.data_register(0), Some(0x0000_00ff));
        assert_eq!(probe.cpu.data_register(1), Some(0x0000_ffff));
        assert_eq!(probe.cpu.data_register(2), Some(0xffff_ffff));
        let diagnostics = probe.access_diagnostics();
        assert_eq!(diagnostics.unmapped_read_count, 7);
        assert_eq!(diagnostics.unmapped_write_count, 7);
        assert_eq!(diagnostics.unmapped_access_samples.len(), 14);
    }

    #[test]
    fn reset_uses_opcode_view_while_irq2_vector_uses_data_view() {
        let mut data = vec![0xff; 0x400];
        data[0..4].copy_from_slice(&0x1111_1111_u32.to_be_bytes());
        data[4..8].copy_from_slice(&0x2222_2222_u32.to_be_bytes());
        data[CPS2_IRQ2_VECTOR..CPS2_IRQ2_VECTOR + 4]
            .copy_from_slice(&0x0000_0220_u32.to_be_bytes());

        let mut opcodes = vec![0xff; 0x400];
        opcodes[0..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
        opcodes[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        opcodes[CPS2_IRQ2_VECTOR..CPS2_IRQ2_VECTOR + 4]
            .copy_from_slice(&0x0000_0240_u32.to_be_bytes());
        opcodes[0x100..0x104].copy_from_slice(&[0x4e, 0x72, 0x20, 0x00]); // STOP #$2000
        opcodes[0x220..0x222].copy_from_slice(&[0x60, 0xfe]);

        let media = Cps2BoardMedia {
            selected_set_id: "dual-view-probe".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: data.into(),
            main_cpu_opcodes: Some(opcodes.into()),
            graphics: Arc::from([]),
            audio_cpu: Arc::from([]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0x6b; 32],
        };

        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();
        assert_eq!(probe.pc(), 0x100);

        let summary = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();

        assert!(summary.vblank_irq2_accepted);
        assert_eq!(summary.pc, 0x220);
    }

    #[test]
    fn trap0_uses_data_view_after_opcode_view_reset() {
        let mut data = vec![0xff; 0x400];
        data[CPS2_TRAP0_EXCEPTION_VECTOR as usize * 4
            ..CPS2_TRAP0_EXCEPTION_VECTOR as usize * 4 + 4]
            .copy_from_slice(&0x0000_0220_u32.to_be_bytes());

        let mut opcodes = vec![0xff; 0x400];
        opcodes[0..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
        opcodes[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        opcodes[CPS2_TRAP0_EXCEPTION_VECTOR as usize * 4
            ..CPS2_TRAP0_EXCEPTION_VECTOR as usize * 4 + 4]
            .copy_from_slice(&0x0000_0240_u32.to_be_bytes());
        opcodes[0x100..0x102].copy_from_slice(&[0x4e, 0x40]); // TRAP #0
        opcodes[0x220..0x222].copy_from_slice(&[0x60, 0xfe]); // BRA.S $220
        opcodes[0x240..0x242].copy_from_slice(&[0x60, 0xfe]); // Distinct opcode-view target.

        let media = Cps2BoardMedia {
            selected_set_id: "trap-data-view-probe".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: data.into(),
            main_cpu_opcodes: Some(opcodes.into()),
            graphics: Arc::from([]),
            audio_cpu: Arc::from([]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0x74; 32],
        };

        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();
        assert_eq!(probe.pc(), 0x100);

        let summary = probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();

        assert_eq!(summary.pc, 0x220);
        assert_eq!(probe.pc(), 0x220);
    }

    #[test]
    fn trap0_vector_diagnostic_compares_views_without_changing_data_view_dispatch() {
        let mut data = vec![0xff; 0x400];
        data[CPS2_TRAP0_EXCEPTION_VECTOR as usize * 4
            ..CPS2_TRAP0_EXCEPTION_VECTOR as usize * 4 + 4]
            .copy_from_slice(&0x0000_0101_u32.to_be_bytes());

        let mut opcodes = vec![0xff; 0x400];
        opcodes[0..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
        opcodes[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        // The diagnostic must apply the same 24-bit address mask as the
        // opcode bus before deciding whether this target is in range.
        opcodes[CPS2_TRAP0_EXCEPTION_VECTOR as usize * 4
            ..CPS2_TRAP0_EXCEPTION_VECTOR as usize * 4 + 4]
            .copy_from_slice(&0x0100_0200_u32.to_be_bytes());
        opcodes[0x100..0x102].copy_from_slice(&[0x4e, 0x40]); // TRAP #0
        opcodes[0x200..0x202].copy_from_slice(&[0x60, 0xfe]);

        let media = Cps2BoardMedia {
            selected_set_id: "trap-vector-diagnostic".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: data.into(),
            main_cpu_opcodes: Some(opcodes.into()),
            graphics: Arc::from([]),
            audio_cpu: Arc::from([]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0x72; 32],
        };
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();
        let pc_before_diagnostic = probe.pc();
        let access_before_diagnostic = probe.access_diagnostics();

        let facts = probe.trap0_exception_vector_view_facts().unwrap();

        assert_eq!(probe.pc(), pc_before_diagnostic);
        assert_eq!(probe.access_diagnostics(), access_before_diagnostic);
        assert_eq!(
            facts.data_view,
            Cps2ResearchExceptionVectorTargetFacts {
                word_aligned: false,
                instruction_word_in_program_image: true,
            }
        );
        assert_eq!(
            facts.opcode_view,
            Cps2ResearchExceptionVectorTargetFacts {
                word_aligned: true,
                instruction_word_in_program_image: true,
            }
        );

        let error = probe
            .run_frame(Cps2ExecutionProbeInput::default())
            .unwrap_err();
        assert!(error.contains("unaligned CPS-2 word access"), "{error}");
        assert_eq!(
            probe.lifecycle(),
            Cps2ExecutionProbeLifecycle::TerminalFault
        );
    }

    #[test]
    fn last_instruction_next_fetch_facts_follow_opcode_view_after_an_odd_jmp_target() {
        let mut data = vec![0xff; 0x400];
        // This distinct extension would make LEA choose an aligned target if
        // the implementation accidentally read the data view.
        data[0x102..0x104].copy_from_slice(&0x0100_u16.to_be_bytes());

        let mut opcodes = vec![0xff; 0x400];
        opcodes[0..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
        opcodes[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        opcodes[0x100..0x102].copy_from_slice(&0x41f8_u16.to_be_bytes()); // LEA ($0103).W,A0
        opcodes[0x102..0x104].copy_from_slice(&0x0103_u16.to_be_bytes());
        opcodes[0x104..0x106].copy_from_slice(&0x4ed0_u16.to_be_bytes()); // JMP (A0)

        let media = Cps2BoardMedia {
            selected_set_id: "odd-jmp-target-diagnostic".to_owned(),
            program_protection: Cps2ProgramProtection::PlaintextOpcodes,
            main_cpu_data: data.into(),
            main_cpu_opcodes: Some(opcodes.into()),
            graphics: Arc::from([]),
            audio_cpu: Arc::from([]),
            qsound_samples: Arc::from([]),
            identity_sha256: [0x91; 32],
        };
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();

        assert_eq!(probe.last_instruction_next_fetch_target_facts(), None);
        let error = probe
            .run_frame(Cps2ExecutionProbeInput::default())
            .unwrap_err();

        assert!(
            error
                .contains("last completed instruction PC 0x00000104, next fetch target 0x00000103"),
            "{error}"
        );
        assert_eq!(
            probe.last_instruction_next_fetch_target_facts(),
            Some(Cps2ResearchInstructionFetchTargetFacts {
                word_aligned: false,
                instruction_word_in_program_image: true,
            })
        );
        assert_eq!(probe.access_diagnostics().unmapped_read_count, 0);
        assert_eq!(probe.access_diagnostics().unmapped_write_count, 0);
    }

    #[test]
    fn host_buttons_map_to_active_low_board_ports() {
        let input = Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                up: true,
                button_6: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            player2: Cps2ExecutionProbePlayerInput {
                button_3: true,
                button_4: true,
                button_6: true,
                coin: true,
                start: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            service_credit: true,
            ..Cps2ExecutionProbeInput::default()
        };

        let ports = input.to_input_ports();

        assert_eq!(ports.input0 & (1 << 3), 0); // P1 up
        assert_eq!(ports.input0 & (1 << 14), 0); // P2 button 3
        assert_eq!(ports.input1 & (1 << 2), 0); // P1 button 6
        assert_eq!(ports.input1 & (1 << 4), 0); // P2 button 4
        assert_eq!(ports.input2 & 0x3304, 0); // P1/P2 coin, service, P1/P2 start
        assert_eq!(ports.input2 & (1 << 14), 0); // P2 button 6
        assert_ne!(ports.input2 & 0x0003, 0); // EEPROM/test lines remain released
        assert_ne!(ports.input0 & (1 << 4), 0); // P1 button 1 remains released
        assert_eq!(ports.volume_network, 0xe021);
        assert_eq!(ports.development_dips, [0xff; 3]);
    }

    #[test]
    fn explicit_quiz_layout_latches_quiz_wiring_into_the_probe() {
        let media = board_media(Cps2ProgramProtection::PlaintextOpcodes, [0x60, 0xfe, 0, 0]);
        let mut probe =
            Cps2ExecutionProbe::new_with_input_layout(&media, Cps2InputLayout::QuizFourButtons)
                .unwrap();
        let input = Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                button_1: true,
                button_4: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        };

        probe.run_frame(input).unwrap();

        assert_eq!(probe.input_layout(), Cps2InputLayout::QuizFourButtons);
        assert_eq!(
            probe.input_ports(),
            input.to_input_ports_with_layout(Cps2InputLayout::QuizFourButtons)
        );
    }

    #[test]
    fn output_is_explicitly_an_opaque_black_execution_probe_placeholder() {
        let media = board_media(Cps2ProgramProtection::PlaintextOpcodes, [0x60, 0xfe, 0, 0]);
        let probe = Cps2ExecutionProbe::new(&media).unwrap();

        let output = probe.output();

        assert_eq!(output.width, 384);
        assert_eq!(output.height, 224);
        assert_eq!(output.rgba.len(), 384 * 224 * 4);
        assert!(output.label.contains("execution probe placeholder"));
        assert!(
            output
                .label
                .contains("graphics and QSound are not implemented")
        );
        assert!(
            output
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [0, 0, 0, 0xff])
        );
    }

    #[test]
    fn qndream_runtime_renders_vblank_buffered_objects_and_replays_from_checkpoint() {
        let mut media = board_media(Cps2ProgramProtection::PlaintextOpcodes, [0x60, 0xfe, 0, 0]);
        media.selected_set_id = "qndream".to_owned();
        let mut graphics = vec![0; crate::video::CPS2_GRAPHICS_BANK_BYTES];
        graphics[0] = 0x80;
        media.graphics = graphics.into();
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();

        {
            let bus = probe.cpu.bus_mut();
            let mut write_word = |address: u32, value: u16| {
                let [high, low] = value.to_be_bytes();
                bus.write_data8(address, high);
                bus.write_data8(address + 1, low);
            };
            write_word(0x0090_0002, 0xff00); // palette entry 1
            write_word(0x0080_0170, 0x0001); // palette page 0 enabled
            write_word(0x0080_010a, 0x0000); // copy palette from graphics RAM
            write_word(0x0070_0000, 0x2000); // priority 1, raw X 0
            write_word(0x0070_0002, 0x0000); // raw Y 0
            write_word(0x0070_0004, 0x0000); // tile 0
            write_word(0x0070_0006, 0x0000); // palette 0, one tile
            write_word(0x0070_000a, 0x8000); // next-entry terminator
        }

        probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        let checkpoint = probe.checkpoint().unwrap();
        probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        let first_report = probe.last_video_report().unwrap();
        let first_frame = probe.output().rgba.to_vec();

        assert_eq!(&first_frame[..4], &[255, 0, 0, 255]);
        assert_eq!(first_report.active_object_bank, 0);
        assert_eq!(first_report.object_entries_considered, 1);
        assert!(first_report.opaque_object_pixels > 0);
        assert_eq!(
            probe.output().label,
            CPS2_RESEARCH_GUEST_FRAMEBUFFER_OUTPUT_LABEL
        );

        probe.restore_checkpoint(&checkpoint).unwrap();
        probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        assert_eq!(probe.last_video_report(), Some(first_report));
        assert_eq!(probe.output().rgba, first_frame);
    }

    #[test]
    fn mvsc_runtime_selects_its_research_video_profile() {
        let mut media = board_media(Cps2ProgramProtection::PlaintextOpcodes, [0x60, 0xfe, 0, 0]);
        media.selected_set_id = "mvsc".to_owned();
        media.graphics = vec![0; crate::video::CPS2_GRAPHICS_BANK_BYTES].into();

        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();

        assert!(probe.video.is_some());
        probe.run_frame(Cps2ExecutionProbeInput::default()).unwrap();
        assert_eq!(
            probe.output().label,
            CPS2_RESEARCH_GUEST_FRAMEBUFFER_OUTPUT_LABEL
        );
    }

    /// Emits only board-register and aggregate-pixel facts. It intentionally
    /// excludes archive paths, hashes, ROM bytes and decrypted opcode data.
    ///
    /// This is an ignored diagnosis aid for comparing explicitly supplied
    /// local CPS-2 media while investigating a renderer mismatch.
    #[test]
    #[ignore = "requires an explicitly supplied local CPS-2 ROM root"]
    fn local_registered_sets_publish_non_sensitive_video_pipeline_facts() {
        let root = std::env::var_os("LANGAME_CPS2_ROM_ROOT")
            .expect("set LANGAME_CPS2_ROM_ROOT to a local read-only archive directory");
        let requested_set = std::env::var("LANGAME_CPS2_VIDEO_DIAGNOSTIC_SET").ok();
        for selected_set_id in ["qndream", "mvsc", "ssf2"] {
            if requested_set
                .as_deref()
                .is_some_and(|requested| requested != selected_set_id)
            {
                continue;
            }
            let media = local_candidate(Path::new(&root), selected_set_id);
            let execution = match selected_set_id {
                "qndream" => qndream_research_board_manifest()
                    .expect("qndream research manifest")
                    .bind_media(&media)
                    .expect("qndream research media")
                    .prepare()
                    .expect("qndream opcode preparation"),
                "mvsc" => mvsc_research_board_manifest()
                    .expect("mvsc research manifest")
                    .bind_media(&media)
                    .expect("mvsc research media")
                    .prepare()
                    .expect("mvsc opcode preparation"),
                "ssf2" => ssf2_research_board_manifest()
                    .expect("ssf2 research manifest")
                    .bind_media(&media)
                    .expect("ssf2 research media")
                    .prepare()
                    .expect("ssf2 opcode preparation"),
                _ => unreachable!("the registered local set list is exhaustive"),
            };
            let mut probe = execution
                .open_main_audio_probe()
                .expect("registered media must construct a main/audio probe");
            // Construction already installs CPS-A power-on bases. This env only
            // re-seeds the same registers after guest writes for A/B diagnostics.
            let use_cps_a_power_on_defaults =
                std::env::var_os("LANGAME_CPS2_VIDEO_DIAGNOSTIC_CPS_A_POWER_ON_DEFAULTS")
                    .is_some_and(|value| value == "1");
            if use_cps_a_power_on_defaults {
                probe
                    .main_cpu_mut()
                    .apply_research_cps_a_power_on_defaults();
            }
            // Object-pixel evidence arrives later than scroll evidence on the
            // registered sets: mvsc/ssf2 by ~1200 frames, qndream first opaque
            // object around frame 1283. Keep the override env for shorter A/B.
            let frame_limit = std::env::var("LANGAME_CPS2_VIDEO_DIAGNOSTIC_FRAMES")
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .filter(|&value| value != 0)
                .unwrap_or(match selected_set_id {
                    "qndream" => 2400,
                    _ => 1200,
                });
            let mut boot = LocalBootVideoFacts::default();
            for frame in 1..=frame_limit {
                let summary = probe
                    .run_frame(local_diagnostic_input(selected_set_id, frame))
                    .expect("registered media must advance during the bounded diagnostic");
                boot.observe(
                    summary.main_cpu.frame,
                    summary.main_cpu.vblank_irq2_accepted,
                    probe.main_cpu(),
                    active_tilemap_memory_facts(probe.main_cpu())
                        .expect("registered media must retain active tile-map state"),
                );
            }
            let video_facts = video_pipeline_facts(probe.main_cpu())
                .expect("registered media must retain video facts");
            println!(
                "{selected_set_id} cps_a_power_on_defaults={use_cps_a_power_on_defaults}; boot facts: {boot:?}; interrupt facts: {:?}; video write facts: {:?}; video facts: {video_facts:?}",
                local_interrupt_delivery_facts(probe.main_cpu()),
                local_video_write_facts(probe.main_cpu())
                    .expect("registered media must retain write-presence facts"),
            );
        }
    }

    #[derive(Debug, Default, Eq, PartialEq)]
    struct LocalBootVideoFacts {
        sampled_frames: u64,
        vblank_irq2_accepted_frames: u64,
        frames_with_pending_irq2: u64,
        maximum_nonzero_tile_code_words: usize,
        maximum_nonzero_tile_attribute_words: usize,
        observed_object_banks: [bool; 2],
        end_of_frame_ipl_histogram: [u64; 8],
        first_uniform_transparent_fill_frame: Option<u64>,
        last_uniform_transparent_fill_frame: Option<u64>,
        uniform_transparent_fill_frames: u64,
        first_scroll1_nontransparent_tile_frame: Option<u64>,
        first_any_scroll_nontransparent_tile_frame: Option<u64>,
        last_any_scroll_nontransparent_tile_frame: Option<u64>,
        first_opaque_object_frame: Option<u64>,
        maximum_opaque_object_pixels: u64,
        maximum_priority_blocked_object_pixels: u64,
        maximum_object_entries_considered: usize,
    }

    impl LocalBootVideoFacts {
        fn observe(
            &mut self,
            frame: u64,
            vblank_irq2_accepted: bool,
            probe: &Cps2ExecutionProbe,
            tilemaps: LocalActiveTilemapMemoryFacts,
        ) {
            self.sampled_frames += 1;
            self.vblank_irq2_accepted_frames += u64::from(vblank_irq2_accepted);
            self.frames_with_pending_irq2 += u64::from(probe.pending_irq_mask() & 0x02 != 0);
            self.maximum_nonzero_tile_code_words = self
                .maximum_nonzero_tile_code_words
                .max(tilemaps.nonzero_code_words);
            self.maximum_nonzero_tile_attribute_words = self
                .maximum_nonzero_tile_attribute_words
                .max(tilemaps.nonzero_attribute_words);
            if let Some(video) = probe.video.as_ref() {
                self.observed_object_banks[video.active_object_bank] = true;
            }
            let ipl = usize::from((probe.status_register() >> 8) & 7);
            self.end_of_frame_ipl_histogram[ipl] += 1;
            if tilemaps.is_uniform_transparent_fill() {
                self.first_uniform_transparent_fill_frame
                    .get_or_insert(frame);
                self.last_uniform_transparent_fill_frame = Some(frame);
                self.uniform_transparent_fill_frames += 1;
            }
            if tilemaps.nontransparent_tile_codes[0] != 0 {
                self.first_scroll1_nontransparent_tile_frame
                    .get_or_insert(frame);
            }
            if tilemaps
                .nontransparent_tile_codes
                .into_iter()
                .any(|count| count != 0)
            {
                self.first_any_scroll_nontransparent_tile_frame
                    .get_or_insert(frame);
                self.last_any_scroll_nontransparent_tile_frame = Some(frame);
            }
            if let Some(report) = probe.last_video_report() {
                self.maximum_object_entries_considered = self
                    .maximum_object_entries_considered
                    .max(report.object_entries_considered);
                self.maximum_opaque_object_pixels = self
                    .maximum_opaque_object_pixels
                    .max(report.opaque_object_pixels);
                self.maximum_priority_blocked_object_pixels = self
                    .maximum_priority_blocked_object_pixels
                    .max(report.priority_blocked_object_pixels);
                if report.opaque_object_pixels > 0 {
                    self.first_opaque_object_frame.get_or_insert(frame);
                }
            }
        }
    }

    #[derive(Debug, Default, Eq, PartialEq)]
    struct LocalActiveTilemapMemoryFacts {
        nonzero_code_words: usize,
        nonzero_attribute_words: usize,
        distinct_tile_codes: [usize; 3],
        nontransparent_tile_codes: [usize; 3],
    }

    impl LocalActiveTilemapMemoryFacts {
        fn is_uniform_transparent_fill(&self) -> bool {
            self.nonzero_code_words == 3 * 64 * 64
                && self.distinct_tile_codes == [1; 3]
                && self.nontransparent_tile_codes == [0; 3]
        }
    }

    #[derive(Debug, Default, Eq, PartialEq)]
    struct LocalVideoWriteFacts {
        cps_a_byte_writes: u64,
        cps_a_nonzero_byte_writes: u64,
        cps_b_byte_writes: u64,
        cps_b_nonzero_byte_writes: u64,
        object_byte_writes: u64,
        object_nonzero_byte_writes: u64,
        active_tile_code_byte_writes: usize,
        active_tile_code_nonzero_byte_writes: usize,
        active_tile_attribute_byte_writes: usize,
        active_tile_attribute_nonzero_byte_writes: usize,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct LocalInterruptLevelFacts {
        requested: u64,
        masked: u64,
        acknowledged: u64,
        request_ipl_histogram: [u64; 8],
    }

    #[derive(Debug, Eq, PartialEq)]
    struct LocalInterruptDeliveryFacts {
        irq2: LocalInterruptLevelFacts,
        irq4: LocalInterruptLevelFacts,
        irq6: LocalInterruptLevelFacts,
        captured_ipl_transitions: usize,
        first_ipl2_to_ipl6: Option<LocalIplTransitionFacts>,
        first_transition_to_ipl6: Option<LocalIplTransitionFacts>,
        first_lower_ipl_to_ipl6: Option<LocalIplTransitionFacts>,
        first_transition_to_ipl0: Option<LocalIplTransitionFacts>,
        first_nonreset_transition_to_ipl0: Option<LocalIplTransitionFacts>,
        first_ipl6_to_ipl0: Option<LocalIplTransitionFacts>,
        first_transition_from_ipl2: Option<LocalIplTransitionFacts>,
        first_irq2_acknowledgement: Option<LocalIplTransitionFacts>,
        first_non_interrupt_exception: Option<LocalExceptionFacts>,
        first_trap_exception: Option<LocalExceptionFacts>,
        first_privilege_violation: Option<LocalExceptionFacts>,
        first_irq2_exception: Option<LocalExceptionFacts>,
        post_first_privilege_flow: Option<LocalPostPrivilegeFlowFacts>,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct LocalIplTransitionFacts {
        source: crate::main_cpu::Cps2ResearchIplTransitionSource,
        move_to_status_operand: Option<crate::main_cpu::Cps2ResearchMoveToStatusOperand>,
        interrupt_level: Option<u8>,
        before_status_register: u16,
        after_status_register: u16,
        program_counter: u32,
        next_fetch_target: u32,
        preceding_instruction: Option<LocalInstructionTraceFacts>,
        exception_observed: bool,
        rte_frame_before: Option<LocalExceptionFrameFacts>,
        stack_pointer_delta: i32,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct LocalExceptionFrameFacts {
        saved_status_register: u16,
        return_target: u32,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct LocalExceptionFacts {
        kind: crate::main_cpu::Cps2ResearchExceptionKind,
        interrupt_level: Option<u8>,
        before_status_register: u16,
        after_status_register: u16,
        program_counter: u32,
        next_fetch_target: u32,
        preceding_instruction: Option<LocalInstructionTraceFacts>,
        exception_frame: Option<LocalExceptionFrameFacts>,
        stack_pointer_delta: i32,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct LocalInstructionTraceFacts {
        program_counter: u32,
        next_fetch_target: u32,
        semantics: crate::main_cpu::Cps2ResearchInstructionSemantics,
        decrement_and_branch_counter_low_word: Option<u16>,
    }

    /// Bounded redacted control-flow evidence beginning immediately after the
    /// privilege-vector's initial SR setup. It deliberately retains neither
    /// instruction words nor data read from a mapped device.
    #[derive(Debug, Eq, PartialEq)]
    struct LocalPostPrivilegeFlowFacts {
        captured_instruction_count: usize,
        first_instructions: Vec<LocalPostPrivilegeInstructionFacts>,
        control_transfers: Vec<LocalPostPrivilegeInstructionFacts>,
        last_instruction: Option<LocalPostPrivilegeInstructionFacts>,
        first_stop: Option<LocalPostPrivilegeInstructionFacts>,
        first_dbcc_termination: Option<LocalPostPrivilegeInstructionFacts>,
        dbcc_terminations: Vec<LocalPostPrivilegeInstructionFacts>,
        first_dbcc_termination_window: Vec<LocalPostPrivilegeInstructionFacts>,
        most_repeated_edge: Option<LocalRepeatedControlFlowEdgeFacts>,
        post_exception_count: usize,
        first_post_exception: Option<LocalExceptionFacts>,
        most_repeated_exception: Option<LocalRepeatedExceptionFacts>,
        read_categories: Vec<LocalBusCategoryFacts>,
        input_state_changed: [bool; 3],
        lifetime_read_categories: Vec<LocalBusCategoryFacts>,
        lifetime_write_categories: Vec<LocalBusCategoryFacts>,
        lifetime_input_state_changed: [bool; 3],
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct LocalPostPrivilegeInstructionFacts {
        program_counter: u32,
        next_fetch_target: u32,
        semantics: crate::main_cpu::Cps2ResearchInstructionSemantics,
        decrement_and_branch_counter_low_word: Option<u16>,
        status_register: u16,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct LocalRepeatedControlFlowEdgeFacts {
        program_counter: u32,
        next_fetch_target: u32,
        executions: u64,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct LocalRepeatedExceptionFacts {
        kind: crate::main_cpu::Cps2ResearchExceptionKind,
        program_counter: u32,
        next_fetch_target: u32,
        occurrences: u64,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct LocalBusCategoryFacts {
        category: crate::bus::Cps2ResearchBusCategory,
        count: u64,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct LocalVideoPipelineFacts {
        program_counter: u32,
        status_register: u16,
        pending_irq_mask: u8,
        access_diagnostics: Cps2BusAccessDiagnostics,
        report: Cps2ResearchVideoFrameReport,
        replayed_report: Cps2ResearchVideoFrameReport,
        active_object_bank: usize,
        cps_a: [u16; 11],
        cps_b: [u16; 2],
        raster_registers: [u16; 3],
        output: [u16; 6],
        graphics_ram_nonzero_words: usize,
        palette_nonzero_words: usize,
        layers: [LocalTilemapFacts; 3],
        objects: LocalObjectFacts,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct LocalTilemapFacts {
        enabled: bool,
        map_base_in_range: bool,
        nonzero_entry_words: usize,
        nonzero_code_words: usize,
        nonzero_attribute_words: usize,
        distinct_tile_codes: usize,
        tile_codes_with_nontransparent_pen: usize,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct LocalObjectEntryPlacementSample {
        raw_x: u16,
        raw_y: u16,
        code: u16,
        attribute: u16,
        adjusted_x: usize,
        adjusted_y: usize,
        width_tiles: usize,
        height_tiles: usize,
        relative: bool,
        root_has_nontransparent_pen: bool,
        root_viewport_overlap: bool,
        footprint_viewport_overlap: bool,
        mapped_root_tile_code: usize,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct LocalObjectFacts {
        entries_before_terminator: usize,
        root_tiles_with_nontransparent_pen: usize,
        obj_xoffs: usize,
        obj_yoffs: usize,
        entries_with_root_viewport_overlap: usize,
        entries_with_footprint_viewport_overlap: usize,
        nontransparent_roots_with_viewport_overlap: usize,
        first_entry_samples: Vec<LocalObjectEntryPlacementSample>,
    }

    fn local_candidate(root: &Path, selected_set_id: &str) -> Cps2Media {
        let archive_path = root.join(format!("{selected_set_id}.zip"));
        let archive_bytes = std::fs::metadata(&archive_path)
            .expect("registered local CPS-2 archive metadata")
            .len();
        let mut reader = BufReader::new(
            File::open(&archive_path).expect("registered local CPS-2 archive can be opened"),
        );
        let mut digest = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = reader
                .read(&mut buffer)
                .expect("registered local CPS-2 archive can be read");
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
        let content =
            Cps2ContentManifest::new(selected_set_id, archive_bytes, digest.finalize().into())
                .expect("registered local CPS-2 archive identity is valid");
        Cps2Media::parse_candidate_from_reader(
            BufReader::new(
                File::open(&archive_path).expect("registered local CPS-2 archive can be reopened"),
            ),
            &content,
        )
        .expect("registered local CPS-2 archive satisfies its candidate contract")
    }

    fn video_pipeline_facts(probe: &Cps2ExecutionProbe) -> Result<LocalVideoPipelineFacts, String> {
        let video = probe
            .video
            .as_ref()
            .ok_or_else(|| "registered local media has no video profile".to_owned())?;
        let bus = probe.cpu.bus();
        let cps_a = bus.cps_a_registers();
        let cps_b = bus.cps_b_registers();
        let frame = Cps2ResearchVideoFrameState::new(
            video.active_object_bank,
            &video.latched_output,
            &video.buffered_objects,
        )
        .map_err(|error| format!("video diagnostic frame state: {error}"))?;
        let views = Cps2ResearchVideoViews::new(
            video.graphics.as_bytes(),
            cps_a,
            cps_b,
            bus.gfx_ram(),
            bus.palette_ram(),
            frame,
        )
        .map_err(|error| format!("video diagnostic views: {error}"))?;
        let mut replayed_frame = vec![0; CPS2_FRAMEBUFFER_BYTES];
        let replayed_report = Cps2ResearchVideoRenderer::new()
            .render_frame(&views, &video.wiring, &mut replayed_frame)
            .map_err(|error| format!("video diagnostic replay: {error}"))?;

        Ok(LocalVideoPipelineFacts {
            program_counter: probe.pc(),
            status_register: probe.status_register(),
            pending_irq_mask: probe.pending_irq_mask(),
            access_diagnostics: probe.access_diagnostics(),
            report: video
                .last_report
                .ok_or_else(|| "registered local media has no published frame report".to_owned())?,
            replayed_report,
            active_object_bank: video.active_object_bank,
            cps_a: [
                read_word(cps_a, 0x02),
                read_word(cps_a, 0x04),
                read_word(cps_a, 0x06),
                read_word(cps_a, 0x0a),
                read_word(cps_a, 0x0c),
                read_word(cps_a, 0x0e),
                read_word(cps_a, 0x10),
                read_word(cps_a, 0x12),
                read_word(cps_a, 0x14),
                read_word(cps_a, 0x16),
                read_word(cps_a, 0x22),
            ],
            cps_b: [read_word(cps_b, 0x26), read_word(cps_b, 0x30)],
            raster_registers: [
                read_word(cps_b, 0x0e),
                read_word(cps_b, 0x10),
                read_word(cps_b, 0x12),
            ],
            output: read_words(&video.latched_output),
            graphics_ram_nonzero_words: count_nonzero_words(bus.gfx_ram()),
            palette_nonzero_words: count_nonzero_words(bus.palette_ram()),
            layers: layer_facts(&views, &video.wiring)?,
            objects: object_facts(&views, &video.wiring)?,
        })
    }

    fn with_local_video_views<T>(
        probe: &Cps2ExecutionProbe,
        operation: impl FnOnce(
            &Cps2ResearchVideoViews<'_>,
            &Cps2ResearchVideoWiring,
        ) -> Result<T, String>,
    ) -> Result<T, String> {
        let video = probe
            .video
            .as_ref()
            .ok_or_else(|| "registered local media has no video profile".to_owned())?;
        let bus = probe.cpu.bus();
        let frame = Cps2ResearchVideoFrameState::new(
            video.active_object_bank,
            &video.latched_output,
            &video.buffered_objects,
        )
        .map_err(|error| format!("video diagnostic frame state: {error}"))?;
        let views = Cps2ResearchVideoViews::new(
            video.graphics.as_bytes(),
            bus.cps_a_registers(),
            bus.cps_b_registers(),
            bus.gfx_ram(),
            bus.palette_ram(),
            frame,
        )
        .map_err(|error| format!("video diagnostic views: {error}"))?;
        operation(&views, &video.wiring)
    }

    fn active_tilemap_memory_facts(
        probe: &Cps2ExecutionProbe,
    ) -> Result<LocalActiveTilemapMemoryFacts, String> {
        with_local_video_views(probe, |views, wiring| {
            let mut facts = LocalActiveTilemapMemoryFacts::default();
            for (layer_index, layer) in wiring.scroll_layers.into_iter().enumerate() {
                let map_base = local_tilemap_base(views, wiring, layer)?;
                let map_end = map_base
                    .checked_add(0x4000)
                    .ok_or_else(|| "tile-map end overflow".to_owned())?;
                let map = views
                    .gfx_ram
                    .get(map_base..map_end)
                    .ok_or_else(|| "active tile-map is outside graphics RAM".to_owned())?;
                let mut tile_codes = BTreeSet::new();
                for entry in map.as_chunks::<4>().0 {
                    let code = read_word(entry, 0);
                    facts.nonzero_code_words += usize::from(code != 0);
                    facts.nonzero_attribute_words += usize::from(read_word(entry, 2) != 0);
                    tile_codes
                        .insert(usize::from(code & layer.tile_code_mask) + layer.tile_code_offset);
                }
                facts.distinct_tile_codes[layer_index] = tile_codes.len();
                facts.nontransparent_tile_codes[layer_index] = tile_codes
                    .iter()
                    .filter(|&&tile_code| {
                        tile_has_nontransparent_pen(views.graphics_rom, tile_code, layer.tile_size)
                    })
                    .count();
            }
            Ok(facts)
        })
    }

    fn local_interrupt_delivery_facts(probe: &Cps2ExecutionProbe) -> LocalInterruptDeliveryFacts {
        let ledger = probe.cpu.interrupt_delivery_ledger();
        LocalInterruptDeliveryFacts {
            irq2: local_interrupt_level_facts(ledger, 2),
            irq4: local_interrupt_level_facts(ledger, 4),
            irq6: local_interrupt_level_facts(ledger, 6),
            captured_ipl_transitions: ledger.ipl_transitions().len(),
            first_ipl2_to_ipl6: ledger
                .first_ipl2_to_ipl6()
                .as_ref()
                .map(local_ipl_transition_facts),
            first_transition_to_ipl6: ledger
                .first_transition_to_ipl6()
                .as_ref()
                .map(local_ipl_transition_facts),
            first_lower_ipl_to_ipl6: ledger
                .first_lower_ipl_to_ipl6()
                .as_ref()
                .map(local_ipl_transition_facts),
            first_transition_to_ipl0: ledger
                .first_transition_to_ipl0()
                .as_ref()
                .map(local_ipl_transition_facts),
            first_nonreset_transition_to_ipl0: ledger
                .first_nonreset_transition_to_ipl0()
                .as_ref()
                .map(local_ipl_transition_facts),
            first_ipl6_to_ipl0: ledger
                .first_ipl6_to_ipl0()
                .as_ref()
                .map(local_ipl_transition_facts),
            first_transition_from_ipl2: ledger
                .first_transition_from_ipl2()
                .as_ref()
                .map(local_ipl_transition_facts),
            first_irq2_acknowledgement: ledger
                .first_irq2_acknowledgement()
                .as_ref()
                .map(local_ipl_transition_facts),
            first_non_interrupt_exception: ledger
                .first_non_interrupt_exception()
                .as_ref()
                .map(local_exception_facts),
            first_trap_exception: ledger
                .first_trap_exception()
                .as_ref()
                .map(local_exception_facts),
            first_privilege_violation: ledger
                .first_privilege_violation()
                .as_ref()
                .map(local_exception_facts),
            first_irq2_exception: ledger
                .first_irq2_exception()
                .as_ref()
                .map(local_exception_facts),
            post_first_privilege_flow: local_post_first_privilege_flow_facts(probe),
        }
    }

    fn local_post_first_privilege_flow_facts(
        probe: &Cps2ExecutionProbe,
    ) -> Option<LocalPostPrivilegeFlowFacts> {
        let ledger = probe.cpu.interrupt_delivery_ledger();
        ledger.input_reads_at_first_privilege()?;
        let captured = ledger.post_first_privilege_instructions();
        // The first captured instruction is the privilege-vector's initial
        // MOVE #...,SR at 0x2b8. The requested observation window starts at
        // the following fetch (0x2bc) and does not include that setup.
        let captured = captured.get(1..).unwrap_or_default();
        let instructions = captured
            .iter()
            .map(local_post_privilege_instruction_facts)
            .collect::<Vec<_>>();
        let mut edge_counts = BTreeMap::<(u32, u32), u64>::new();
        for instruction in &instructions {
            *edge_counts
                .entry((instruction.program_counter, instruction.next_fetch_target))
                .or_default() += 1;
        }
        let most_repeated_edge = edge_counts
            .into_iter()
            .max_by_key(|(_, executions)| *executions)
            .and_then(|((program_counter, next_fetch_target), executions)| {
                (executions > 1).then_some(LocalRepeatedControlFlowEdgeFacts {
                    program_counter,
                    next_fetch_target,
                    executions,
                })
            });
        let exceptions = ledger.post_first_privilege_exceptions();
        let mut exception_counts = BTreeMap::<(u8, u32, u32), u64>::new();
        for exception in exceptions {
            *exception_counts
                .entry((
                    local_exception_kind_index(exception.kind),
                    exception.program_counter,
                    exception.next_fetch_target,
                ))
                .or_default() += 1;
        }
        let most_repeated_exception = exception_counts
            .into_iter()
            .max_by_key(|(_, occurrences)| *occurrences)
            .and_then(
                |((kind_index, program_counter, next_fetch_target), occurrences)| {
                    (occurrences > 1).then_some(LocalRepeatedExceptionFacts {
                        kind: local_exception_kind_from_index(kind_index),
                        program_counter,
                        next_fetch_target,
                        occurrences,
                    })
                },
            );
        let bus_facts = probe.cpu.bus().research_post_privilege_bus_facts();
        let lifetime_bus_facts = probe.cpu.bus().research_post_privilege_lifetime_bus_facts();

        Some(LocalPostPrivilegeFlowFacts {
            captured_instruction_count: instructions.len(),
            first_instructions: instructions.iter().take(12).cloned().collect(),
            control_transfers: instructions
                .iter()
                .filter(|instruction| {
                    instruction.semantics
                        != crate::main_cpu::Cps2ResearchInstructionSemantics::Other
                })
                .take(16)
                .cloned()
                .collect(),
            last_instruction: instructions.last().cloned(),
            first_stop: instructions
                .iter()
                .find(|instruction| {
                    instruction.semantics == crate::main_cpu::Cps2ResearchInstructionSemantics::Stop
                })
                .cloned(),
            first_dbcc_termination: ledger
                .first_post_privilege_dbcc_termination()
                .as_ref()
                .map(local_post_privilege_instruction_facts),
            dbcc_terminations: ledger
                .post_first_privilege_dbcc_terminations()
                .iter()
                .map(local_post_privilege_instruction_facts)
                .collect(),
            first_dbcc_termination_window: ledger
                .post_first_privilege_dbcc_termination_instructions()
                .iter()
                .map(local_post_privilege_instruction_facts)
                .collect(),
            most_repeated_edge,
            post_exception_count: exceptions.len(),
            first_post_exception: exceptions.first().map(local_exception_facts),
            most_repeated_exception,
            read_categories: bus_facts
                .read_categories
                .into_iter()
                .map(|fact| LocalBusCategoryFacts {
                    category: fact.category,
                    count: fact.count,
                })
                .collect(),
            input_state_changed: bus_facts.input_state_changed,
            lifetime_read_categories: lifetime_bus_facts
                .read_categories
                .into_iter()
                .map(|fact| LocalBusCategoryFacts {
                    category: fact.category,
                    count: fact.count,
                })
                .collect(),
            lifetime_write_categories: lifetime_bus_facts
                .write_categories
                .into_iter()
                .map(|fact| LocalBusCategoryFacts {
                    category: fact.category,
                    count: fact.count,
                })
                .collect(),
            lifetime_input_state_changed: lifetime_bus_facts.input_state_changed,
        })
    }

    fn local_post_privilege_instruction_facts(
        instruction: &crate::main_cpu::Cps2ResearchPostPrivilegeInstruction,
    ) -> LocalPostPrivilegeInstructionFacts {
        LocalPostPrivilegeInstructionFacts {
            program_counter: instruction.trace.program_counter,
            next_fetch_target: instruction.trace.next_fetch_target,
            semantics: instruction.trace.semantics,
            decrement_and_branch_counter_low_word: instruction
                .trace
                .decrement_and_branch_counter_low_word,
            status_register: instruction.status_register,
        }
    }

    fn local_exception_kind_index(kind: crate::main_cpu::Cps2ResearchExceptionKind) -> u8 {
        match kind {
            crate::main_cpu::Cps2ResearchExceptionKind::AddressError => 0,
            crate::main_cpu::Cps2ResearchExceptionKind::IllegalInstruction => 1,
            crate::main_cpu::Cps2ResearchExceptionKind::Trap => 2,
            crate::main_cpu::Cps2ResearchExceptionKind::PrivilegeViolation => 3,
            crate::main_cpu::Cps2ResearchExceptionKind::UnimplementedInstruction => 4,
            crate::main_cpu::Cps2ResearchExceptionKind::Interrupt => 5,
        }
    }

    fn local_exception_kind_from_index(index: u8) -> crate::main_cpu::Cps2ResearchExceptionKind {
        match index {
            0 => crate::main_cpu::Cps2ResearchExceptionKind::AddressError,
            1 => crate::main_cpu::Cps2ResearchExceptionKind::IllegalInstruction,
            2 => crate::main_cpu::Cps2ResearchExceptionKind::Trap,
            3 => crate::main_cpu::Cps2ResearchExceptionKind::PrivilegeViolation,
            4 => crate::main_cpu::Cps2ResearchExceptionKind::UnimplementedInstruction,
            5 => crate::main_cpu::Cps2ResearchExceptionKind::Interrupt,
            _ => unreachable!("exception kinds are exhaustively indexed"),
        }
    }

    fn local_ipl_transition_facts(
        transition: &crate::main_cpu::Cps2ResearchIplTransition,
    ) -> LocalIplTransitionFacts {
        LocalIplTransitionFacts {
            source: transition.source,
            move_to_status_operand: transition.move_to_status_operand,
            interrupt_level: transition.interrupt_level,
            before_status_register: transition.before_status_register,
            after_status_register: transition.after_status_register,
            program_counter: transition.program_counter,
            next_fetch_target: transition.next_fetch_target,
            preceding_instruction: transition.preceding_instruction.map(|instruction| {
                LocalInstructionTraceFacts {
                    program_counter: instruction.program_counter,
                    next_fetch_target: instruction.next_fetch_target,
                    semantics: instruction.semantics,
                    decrement_and_branch_counter_low_word: instruction
                        .decrement_and_branch_counter_low_word,
                }
            }),
            exception_observed: transition.exception_observed,
            rte_frame_before: transition.rte_frame_before.map(local_exception_frame_facts),
            stack_pointer_delta: transition.stack_pointer_delta,
        }
    }

    fn local_exception_facts(
        event: &crate::main_cpu::Cps2ResearchExceptionEvent,
    ) -> LocalExceptionFacts {
        LocalExceptionFacts {
            kind: event.kind,
            interrupt_level: event.interrupt_level,
            before_status_register: event.before_status_register,
            after_status_register: event.after_status_register,
            program_counter: event.program_counter,
            next_fetch_target: event.next_fetch_target,
            preceding_instruction: event.preceding_instruction.map(|instruction| {
                LocalInstructionTraceFacts {
                    program_counter: instruction.program_counter,
                    next_fetch_target: instruction.next_fetch_target,
                    semantics: instruction.semantics,
                    decrement_and_branch_counter_low_word: instruction
                        .decrement_and_branch_counter_low_word,
                }
            }),
            exception_frame: event.exception_frame.map(local_exception_frame_facts),
            stack_pointer_delta: event.stack_pointer_delta,
        }
    }

    fn local_exception_frame_facts(
        frame: crate::main_cpu::Cps2ResearchExceptionFrameFacts,
    ) -> LocalExceptionFrameFacts {
        LocalExceptionFrameFacts {
            saved_status_register: frame.saved_status_register,
            return_target: frame.return_target,
        }
    }

    fn local_interrupt_level_facts(
        ledger: &crate::main_cpu::Cps2ResearchInterruptDeliveryLedger,
        level: u8,
    ) -> LocalInterruptLevelFacts {
        LocalInterruptLevelFacts {
            requested: ledger.requested_by_level(level),
            masked: ledger.masked_by_level(level),
            acknowledged: ledger.acknowledged_by_level(level),
            request_ipl_histogram: ledger.requested_mask_histogram(level),
        }
    }

    fn local_video_write_facts(probe: &Cps2ExecutionProbe) -> Result<LocalVideoWriteFacts, String> {
        let ledger = probe.cpu.bus().research_video_write_ledger();
        with_local_video_views(probe, |views, wiring| {
            let mut code_offsets = BTreeSet::new();
            let mut attribute_offsets = BTreeSet::new();
            for layer in wiring.scroll_layers {
                let map_base = local_tilemap_base(views, wiring, layer)?;
                let map_end = map_base
                    .checked_add(0x4000)
                    .ok_or_else(|| "tile-map end overflow".to_owned())?;
                if map_end > views.gfx_ram.len() {
                    return Err("active tile-map is outside graphics RAM".to_owned());
                }
                for entry in (map_base..map_end).step_by(4) {
                    code_offsets.extend([entry, entry + 1]);
                    attribute_offsets.extend([entry + 2, entry + 3]);
                }
            }

            Ok(LocalVideoWriteFacts {
                cps_a_byte_writes: ledger.cps_a_byte_writes(),
                cps_a_nonzero_byte_writes: ledger.cps_a_nonzero_byte_writes(),
                cps_b_byte_writes: ledger.cps_b_byte_writes(),
                cps_b_nonzero_byte_writes: ledger.cps_b_nonzero_byte_writes(),
                object_byte_writes: ledger.object_byte_writes(),
                object_nonzero_byte_writes: ledger.object_nonzero_byte_writes(),
                active_tile_code_byte_writes: code_offsets
                    .iter()
                    .filter(|&&offset| ledger.gfx_byte_was_written(offset))
                    .count(),
                active_tile_code_nonzero_byte_writes: code_offsets
                    .iter()
                    .filter(|&&offset| ledger.gfx_byte_was_written_nonzero(offset))
                    .count(),
                active_tile_attribute_byte_writes: attribute_offsets
                    .iter()
                    .filter(|&&offset| ledger.gfx_byte_was_written(offset))
                    .count(),
                active_tile_attribute_nonzero_byte_writes: attribute_offsets
                    .iter()
                    .filter(|&&offset| ledger.gfx_byte_was_written_nonzero(offset))
                    .count(),
            })
        })
    }

    fn local_tilemap_base(
        views: &Cps2ResearchVideoViews<'_>,
        wiring: &Cps2ResearchVideoWiring,
        layer: crate::video::Cps2ScrollLayerWiring,
    ) -> Result<usize, String> {
        let raw_base = usize::from(layer.map_base_register.read(views));
        let map_base = (raw_base << 8 & wiring.gfx_address_mask) & !0x3fff;
        if map_base >= views.gfx_ram.len() {
            return Err("tile-map base is outside graphics RAM".to_owned());
        }
        Ok(map_base)
    }

    fn layer_facts(
        views: &Cps2ResearchVideoViews<'_>,
        wiring: &Cps2ResearchVideoWiring,
    ) -> Result<[LocalTilemapFacts; 3], String> {
        let mut facts = std::array::from_fn(|_| LocalTilemapFacts {
            enabled: false,
            map_base_in_range: false,
            nonzero_entry_words: 0,
            nonzero_code_words: 0,
            nonzero_attribute_words: 0,
            distinct_tile_codes: 0,
            tile_codes_with_nontransparent_pen: 0,
        });
        for (layer_index, layer) in wiring.scroll_layers.into_iter().enumerate() {
            let enabled = !layer.enabled.is_some_and(|flag| !flag.is_set(views))
                && !layer.video_enabled.is_some_and(|flag| !flag.is_set(views));
            let raw_base = usize::from(layer.map_base_register.read(views)) << 8;
            let map_base = (raw_base & wiring.gfx_address_mask) & !0x3fff;
            let map_base_in_range = map_base < views.gfx_ram.len();
            let mut tile_codes = BTreeSet::new();
            let mut nonzero_entry_words = 0;
            let mut nonzero_code_words = 0;
            let mut nonzero_attribute_words = 0;
            if map_base_in_range {
                for row in 0..64 {
                    for column in 0..64 {
                        let map_index = local_tilemap_index(layer_index, column, row);
                        let entry = map_base + map_index * 4;
                        let code_word = read_word(views.gfx_ram, entry);
                        let attribute_word = read_word(views.gfx_ram, entry + 2);
                        nonzero_entry_words += usize::from(code_word != 0);
                        nonzero_entry_words += usize::from(attribute_word != 0);
                        nonzero_code_words += usize::from(code_word != 0);
                        nonzero_attribute_words += usize::from(attribute_word != 0);
                        let code =
                            usize::from(code_word & layer.tile_code_mask) + layer.tile_code_offset;
                        tile_codes.insert(code);
                    }
                }
            }
            let tile_codes_with_nontransparent_pen = tile_codes
                .iter()
                .filter(|&&tile_code| {
                    tile_has_nontransparent_pen(views.graphics_rom, tile_code, layer.tile_size)
                })
                .count();
            facts[layer_index] = LocalTilemapFacts {
                enabled,
                map_base_in_range,
                nonzero_entry_words,
                nonzero_code_words,
                nonzero_attribute_words,
                distinct_tile_codes: tile_codes.len(),
                tile_codes_with_nontransparent_pen,
            };
        }
        Ok(facts)
    }

    fn object_facts(
        views: &Cps2ResearchVideoViews<'_>,
        wiring: &Cps2ResearchVideoWiring,
    ) -> Result<LocalObjectFacts, String> {
        let obj_xoffs = usize::from(read_word(views.frame.latched_output(), 8));
        let obj_yoffs = usize::from(read_word(views.frame.latched_output(), 10));
        let mut entries_before_terminator = 0;
        let mut root_tiles_with_nontransparent_pen = 0;
        let mut entries_with_root_viewport_overlap = 0;
        let mut entries_with_footprint_viewport_overlap = 0;
        let mut nontransparent_roots_with_viewport_overlap = 0;
        let mut first_entry_samples = Vec::new();
        for entry_index in 0..wiring.object.maximum_entries {
            let entry = entry_index * 8;
            let x = read_word(views.frame.buffered_objects, entry);
            let y = read_word(views.frame.buffered_objects, entry + 2);
            let code = read_word(views.frame.buffered_objects, entry + 4);
            let attribute = read_word(views.frame.buffered_objects, entry + 6);
            if y >= 0x8000 || attribute >= 0xff00 {
                break;
            }
            entries_before_terminator += 1;
            let relative = attribute & 0x80 != 0;
            let adjusted_x = diagnostic_adjusted_object_coordinate(
                usize::from(x & 0x03ff),
                obj_xoffs,
                crate::video::CPS2_VISIBLE_X_START,
                relative,
            );
            let adjusted_y = diagnostic_adjusted_object_coordinate(
                usize::from(y & 0x03ff),
                obj_yoffs,
                crate::video::CPS2_VISIBLE_Y_START,
                relative,
            );
            let width_tiles = usize::from(((attribute >> 8) & 0x0f) + 1);
            let height_tiles = usize::from(((attribute >> 12) & 0x0f) + 1);
            let tile_code =
                (usize::from(code) + (usize::from(y & 0x6000) << 3)) & wiring.object.tile_code_mask;
            let root_has_nontransparent_pen = tile_has_nontransparent_pen(
                views.graphics_rom,
                tile_code + wiring.object.tile_code_offset,
                crate::video::Cps2TileSize::Pixels16,
            );
            if root_has_nontransparent_pen {
                root_tiles_with_nontransparent_pen += 1;
            }
            let root_viewport_overlap =
                diagnostic_object_tile_viewport_overlap(wiring, adjusted_x, adjusted_y, 0, 0);
            let footprint_viewport_overlap = (0..height_tiles).any(|row| {
                (0..width_tiles).any(|column| {
                    diagnostic_object_tile_viewport_overlap(
                        wiring, adjusted_x, adjusted_y, column, row,
                    )
                })
            });
            if root_viewport_overlap {
                entries_with_root_viewport_overlap += 1;
            }
            if footprint_viewport_overlap {
                entries_with_footprint_viewport_overlap += 1;
            }
            if root_has_nontransparent_pen && footprint_viewport_overlap {
                nontransparent_roots_with_viewport_overlap += 1;
            }
            if first_entry_samples.len() < 17 {
                first_entry_samples.push(LocalObjectEntryPlacementSample {
                    raw_x: x,
                    raw_y: y,
                    code,
                    attribute,
                    adjusted_x,
                    adjusted_y,
                    width_tiles,
                    height_tiles,
                    relative,
                    root_has_nontransparent_pen,
                    root_viewport_overlap,
                    footprint_viewport_overlap,
                    mapped_root_tile_code: tile_code + wiring.object.tile_code_offset,
                });
            }
        }
        Ok(LocalObjectFacts {
            entries_before_terminator,
            root_tiles_with_nontransparent_pen,
            obj_xoffs,
            obj_yoffs,
            entries_with_root_viewport_overlap,
            entries_with_footprint_viewport_overlap,
            nontransparent_roots_with_viewport_overlap,
            first_entry_samples,
        })
    }

    fn diagnostic_adjusted_object_coordinate(
        coordinate: usize,
        output_offset: usize,
        visible_start: usize,
        relative: bool,
    ) -> usize {
        let space = crate::video::CPS2_SPRITE_COORDINATE_SPACE;
        let output_offset = output_offset & (space - 1);
        let relative_offset = if relative { output_offset } else { 0 };
        (coordinate + relative_offset + visible_start + space - output_offset) & (space - 1)
    }

    fn diagnostic_object_tile_viewport_overlap(
        wiring: &Cps2ResearchVideoWiring,
        object_x: usize,
        object_y: usize,
        column: usize,
        row: usize,
    ) -> bool {
        let base_x = (object_x + column * 16) & 0x03ff;
        let base_y = (object_y + row * 16) & 0x03ff;
        (0..16).any(|y| {
            let hardware_y = (base_y + y) & 0x03ff;
            if !(wiring.viewport_y..wiring.viewport_y + crate::video::CPS2_FRAME_HEIGHT)
                .contains(&hardware_y)
            {
                return false;
            }
            (0..16).any(|x| {
                let hardware_x = (base_x + x) & 0x03ff;
                (wiring.viewport_x..wiring.viewport_x + crate::video::CPS2_FRAME_WIDTH)
                    .contains(&hardware_x)
            })
        })
    }

    fn tile_has_nontransparent_pen(
        graphics: &[u8],
        tile_code: usize,
        tile_size: crate::video::Cps2TileSize,
    ) -> bool {
        let pixels = tile_size.pixels();
        (0..pixels).any(|y| {
            (0..pixels).any(|x| {
                crate::video::decode_planar_4bpp_pixel(graphics, tile_code, tile_size, x, y)
                    .is_ok_and(|pen| pen != crate::video::TRANSPARENT_PEN)
            })
        })
    }

    fn local_tilemap_index(layer: usize, column: usize, row: usize) -> usize {
        match layer {
            0 => (row & 0x1f) + ((column & 0x3f) << 5) + ((row & 0x20) << 6),
            1 => (row & 0x0f) + ((column & 0x3f) << 4) + ((row & 0x30) << 6),
            2 => (row & 0x07) + ((column & 0x3f) << 3) + ((row & 0x38) << 6),
            _ => unreachable!("registered CPS-2 wiring only has three scroll layers"),
        }
    }

    fn local_diagnostic_input(selected_set_id: &str, frame: u64) -> Cps2ExecutionProbeInput {
        match (selected_set_id, frame) {
            ("qndream", 2) => Cps2ExecutionProbeInput {
                player1: Cps2ExecutionProbePlayerInput {
                    button_1: true,
                    button_4: true,
                    coin: true,
                    start: true,
                    ..Cps2ExecutionProbePlayerInput::default()
                },
                ..Cps2ExecutionProbeInput::default()
            },
            ("qndream", 3) => Cps2ExecutionProbeInput {
                player2: Cps2ExecutionProbePlayerInput {
                    button_2: true,
                    button_3: true,
                    coin: true,
                    start: true,
                    ..Cps2ExecutionProbePlayerInput::default()
                },
                ..Cps2ExecutionProbeInput::default()
            },
            (_, 2) => Cps2ExecutionProbeInput {
                player1: Cps2ExecutionProbePlayerInput {
                    right: true,
                    button_1: true,
                    button_4: true,
                    coin: true,
                    start: true,
                    ..Cps2ExecutionProbePlayerInput::default()
                },
                ..Cps2ExecutionProbeInput::default()
            },
            (_, 3) => Cps2ExecutionProbeInput {
                player2: Cps2ExecutionProbePlayerInput {
                    left: true,
                    button_2: true,
                    button_5: true,
                    button_6: true,
                    coin: true,
                    start: true,
                    ..Cps2ExecutionProbePlayerInput::default()
                },
                ..Cps2ExecutionProbeInput::default()
            },
            _ => Cps2ExecutionProbeInput::default(),
        }
    }

    fn read_word(bytes: &[u8], offset: usize) -> u16 {
        u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
    }

    fn read_words(bytes: &[u8]) -> [u16; 6] {
        std::array::from_fn(|index| read_word(bytes, index * 2))
    }

    fn count_nonzero_words(bytes: &[u8]) -> usize {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|word| **word != [0, 0])
            .count()
    }

    #[test]
    fn reset_stack_requires_alignment_but_not_an_immediate_work_ram_mapping() {
        let mut unaligned_stack =
            board_media(Cps2ProgramProtection::PlaintextOpcodes, [0x60, 0xfe, 0, 0]);
        let mut program = unaligned_stack.main_cpu_opcodes.as_ref().unwrap().to_vec();
        program[0..4].copy_from_slice(&0x0000_0301_u32.to_be_bytes());
        unaligned_stack.main_cpu_opcodes = Some(program.into());
        assert!(
            Cps2ExecutionProbe::new(&unaligned_stack)
                .unwrap_err()
                .contains("not word aligned")
        );

        let mut deferred_stack =
            board_media(Cps2ProgramProtection::PlaintextOpcodes, [0x60, 0xfe, 0, 0]);
        let mut program = deferred_stack.main_cpu_opcodes.as_ref().unwrap().to_vec();
        program[0..4].copy_from_slice(&0x0093_0000_u32.to_be_bytes());
        deferred_stack.main_cpu_opcodes = Some(program.into());

        assert!(Cps2ExecutionProbe::new(&deferred_stack).is_ok());
    }

    #[test]
    fn zero_reset_stack_sentinel_is_admitted_when_the_reset_pc_is_valid() {
        let mut media = board_media(Cps2ProgramProtection::PlaintextOpcodes, [0x60, 0xfe, 0, 0]);
        let mut program = media.main_cpu_opcodes.as_ref().unwrap().to_vec();
        program[0..4].copy_from_slice(&0_u32.to_be_bytes());
        media.main_cpu_opcodes = Some(program.into());

        assert!(Cps2ExecutionProbe::new(&media).is_ok());
    }

    #[test]
    fn summary_line_names_the_probe_and_reports_required_counters() {
        let summary = Cps2ExecutionProbeSummary {
            frame: 3,
            pc: 0x1234,
            scheduled_cycles: 20,
            executed_cycles: 24,
            total_executed_cycles: 60,
            instructions: 6,
            total_instructions: 15,
            vblank_irq2_accepted: true,
            stopped: false,
        };

        let line = summary.summary_line();

        assert!(line.starts_with("cps2_execution_probe "));
        assert!(line.contains("frame=3"));
        assert!(line.contains("pc=0x00001234"));
        assert!(line.contains("cycles=24/20"));
        assert!(line.contains("instructions=6"));
    }

    #[test]
    fn failed_frame_faults_the_probe_and_prevents_partial_state_reuse() {
        let media = board_media(
            Cps2ProgramProtection::PlaintextOpcodes,
            [0xa0, 0x00, 0, 0], // unsupported Line-A opcode
        );
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();
        let first_input = Cps2ExecutionProbeInput {
            player1: Cps2ExecutionProbePlayerInput {
                button_1: true,
                ..Cps2ExecutionProbePlayerInput::default()
            },
            ..Cps2ExecutionProbeInput::default()
        };

        let first_error = probe.run_frame(first_input).unwrap_err();
        assert!(
            first_error.contains("frame 1, scanline 0, PC 0xffffffff"),
            "{first_error}"
        );
        assert!(
            first_error.contains("unaligned CPS-2 word access at 0xffffffff"),
            "{first_error}"
        );
        assert!(
            first_error
                .contains("last completed instruction PC 0x00000100, next fetch target 0xffffffff"),
            "{first_error}"
        );
        assert_eq!(probe.frame(), 0);
        assert_eq!(probe.total_executed_cycles(), 0);
        assert_eq!(probe.total_instructions(), 0);
        assert_eq!(probe.fault_reason(), Some(first_error.as_str()));
        assert_eq!(
            probe.lifecycle(),
            Cps2ExecutionProbeLifecycle::TerminalFault
        );
        assert!(probe.checkpoint().is_err());
        let fault_pc = probe.pc();
        let fault_ports = probe.input_ports();

        let second_error = probe
            .run_frame(Cps2ExecutionProbeInput::default())
            .unwrap_err();
        assert!(second_error.contains("terminal fault state"));
        assert_eq!(probe.pc(), fault_pc);
        assert_eq!(probe.input_ports(), fault_ports);
    }

    #[test]
    fn odd_instruction_fetch_fault_retains_the_preceding_control_transfer_context() {
        let media = board_media(
            Cps2ProgramProtection::PlaintextOpcodes,
            [0x60, 0x01, 0, 0], // BRA.S to odd PC $0103
        );
        let mut probe = Cps2ExecutionProbe::new(&media).unwrap();

        let error = probe
            .run_frame(Cps2ExecutionProbeInput::default())
            .unwrap_err();

        assert!(
            error.contains("frame 1, scanline 0, PC 0x00000103"),
            "{error}"
        );
        assert!(
            error.contains("unaligned CPS-2 word access at 0x00000103"),
            "{error}"
        );
        assert!(
            !error.contains("terminal MC68000 Group-0 boundary"),
            "{error}"
        );
        assert!(
            error
                .contains("last completed instruction PC 0x00000100, next fetch target 0x00000103"),
            "{error}"
        );
        assert_eq!(probe.fault_reason(), Some(error.as_str()));
    }
}
