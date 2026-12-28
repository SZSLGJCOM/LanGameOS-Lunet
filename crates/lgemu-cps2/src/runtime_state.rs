//! Board timing and latched raster state.
use super::*;
use crate::main_audio_probe::state::Fault;
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct VideoState {
    active_object_bank: usize,
    latched_output: [u8; 12],
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, _, CPS2_OBJECT_RAM_BYTES>"
    )]
    buffered_objects: Vec<u8>,
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, _, CPS2_FRAMEBUFFER_BYTES>"
    )]
    partial_frame: Vec<u8>,
    next_uncommitted_visible_scanline: usize,
    partial_report: Cps2ResearchVideoFrameReport,
    partial_scroll_layer_mask: u8,
    last_report: Option<Cps2ResearchVideoFrameReport>,
}
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct RuntimeState {
    input_layout: Cps2InputLayout,
    frame: u64,
    total_executed_cycles: u64,
    total_instructions: u64,
    total_raster_irq4_events: u64,
    cycle_debt: u32,
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, _, CPS2_EXECUTION_PROBE_RGBA_BYTES>"
    )]
    execution_probe_rgba: Vec<u8>,
    cpu: crate::main_cpu::state::MainCpuState,
    fault_reason: Option<Fault>,
    video: Option<VideoState>,
}
impl RuntimeState {
    /// Drops the composed pixels and the per-frame render reports, which only describe
    /// presentation. The object buffer, output latch and raster line cursor stay: they decide
    /// later frames. Room digests use this form, never a loadable state.
    pub(crate) fn without_presentation(mut self) -> Self {
        self.execution_probe_rgba = Vec::new();
        if let Some(video) = self.video.as_mut() {
            video.partial_frame = Vec::new();
            video.partial_report = Cps2ResearchVideoFrameReport::default();
            video.partial_scroll_layer_mask = 0;
            video.last_report = None;
        }
        self
    }
}
impl Cps2ExecutionProbeVideo {
    fn save_runtime(&self) -> VideoState {
        VideoState {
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
    fn restore_runtime(&mut self, state: VideoState) -> Result<(), String> {
        if state.active_object_bank > 1
            || state.buffered_objects.len() != CPS2_OBJECT_RAM_BYTES
            || state.partial_frame.len() != CPS2_FRAMEBUFFER_BYTES
            || state.next_uncommitted_visible_scanline > CPS2_FRAME_HEIGHT
            || state.partial_scroll_layer_mask > 7
        {
            return Err("Invalid CPS2 raster output state".into());
        }
        self.active_object_bank = state.active_object_bank;
        self.latched_output = state.latched_output;
        self.buffered_objects = state.buffered_objects;
        self.partial_frame = state.partial_frame;
        self.next_uncommitted_visible_scanline = state.next_uncommitted_visible_scanline;
        self.partial_report = state.partial_report;
        self.partial_scroll_layer_mask = state.partial_scroll_layer_mask;
        self.last_report = state.last_report;
        Ok(())
    }
}
impl Cps2ExecutionProbe {
    pub(crate) fn save_runtime(&self) -> RuntimeState {
        RuntimeState {
            input_layout: self.input_layout,
            frame: self.frame,
            total_executed_cycles: self.total_executed_cycles,
            total_instructions: self.total_instructions,
            total_raster_irq4_events: self.total_raster_irq4_events,
            cycle_debt: self.cycle_debt,
            execution_probe_rgba: self.execution_probe_rgba.clone(),
            cpu: self.cpu.save_runtime(),
            fault_reason: Fault::capture(&self.fault_reason),
            video: self
                .video
                .as_ref()
                .map(Cps2ExecutionProbeVideo::save_runtime),
        }
    }
    pub(crate) fn restore_runtime(&mut self, state: RuntimeState) -> Result<(), String> {
        if state.input_layout != self.input_layout
            || state.cycle_debt > 4096
            || state.execution_probe_rgba.len() != CPS2_EXECUTION_PROBE_RGBA_BYTES
            || state.frame == u64::MAX
            || state.total_executed_cycles
                > u64::MAX - u64::from(CPS2_EXECUTION_PROBE_MAX_CYCLES_PER_FRAME)
            || state.total_instructions
                > u64::MAX - u64::from(CPS2_EXECUTION_PROBE_MAX_INSTRUCTIONS_PER_FRAME)
            || state.total_raster_irq4_events > u64::MAX - u64::from(CPS2_SCANLINES_PER_FRAME)
        {
            return Err("Invalid CPS2 frame scheduler state".into());
        }
        match (&mut self.video, state.video) {
            (Some(target), Some(saved)) => target.restore_runtime(saved)?,
            (None, None) => {}
            _ => return Err("CPS2 state video profile mismatch".into()),
        }
        self.cpu.restore_runtime(state.cpu)?;
        self.fault_reason = Fault::restore(state.fault_reason)?;
        self.input_layout = state.input_layout;
        self.frame = state.frame;
        self.total_executed_cycles = state.total_executed_cycles;
        self.total_instructions = state.total_instructions;
        self.total_raster_irq4_events = state.total_raster_irq4_events;
        self.cycle_debt = state.cycle_debt;
        self.execution_probe_rgba = state.execution_probe_rgba;
        Ok(())
    }
}
