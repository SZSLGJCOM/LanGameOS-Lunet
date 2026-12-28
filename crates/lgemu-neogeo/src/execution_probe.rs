//! Caller-driven MVS CPU execution probe.
//!
//! This binds the self-authored MC68000 and Z80 cores to one immutable MVS
//! board wiring. It intentionally exposes only reset and bounded single-step
//! operations plus an explicit bounded run_frame helper.
//! Full cabinet timing policy is still caller-owned. The sound-command NMI line is observed only at
//! Z80 step boundaries and can schedule one bounded Z80 NMI entry.

use std::fmt;
use std::sync::Arc;

#[path = "state.rs"]
mod state;
pub use state::{
    NEOGEO_ROOM_STATE_SCHEMA_VERSION, NEOGEO_STATE_MAX_BYTES, NEOGEO_STATE_SCHEMA_VERSION,
};

#[cfg(test)]
#[path = "execution_audio_tests.rs"]
mod audio_tests;

#[cfg(test)]
#[path = "execution_frame_tests.rs"]
mod frame_tests;

use lgemu_m68k::{Cpu68000Lite, M68kIrqEntryTiming};
use lgemu_z80::{Z80Cpu, Z80Step};

use crate::fixed_layer::{
    sample_standard_fixed_layer_rgb_scanline, sample_standard_fixed_layer_scanline,
};
use crate::sprite_control::sample_mvs_sprite_scanline_controls;
use crate::sprite_tile_descriptor::sample_mvs_sprite_tile_descriptor;
use crate::watchdog::NeoGeoMvsWatchdog;
use crate::{
    MVS_FIRST_VISIBLE_SCANLINE, MVS_FIXED_LAYER_LOGICAL_WIDTH, MVS_PIXELS_PER_SCANLINE,
    MVS_SCANLINES_PER_FRAME, MVS_SPRITE_LINE_WIDTH, MVS_VBLANK_START_SCANLINE,
    NeoGeoMvsAudioCpuBus, NeoGeoMvsAudioCpuBusError, NeoGeoMvsBoardWiring,
    NeoGeoMvsCartridgeRegion, NeoGeoMvsFixedLayerRgbScanline, NeoGeoMvsFixedLayerSampleError,
    NeoGeoMvsFixedLayerScanline, NeoGeoMvsMainCpuBus, NeoGeoMvsMainCpuBusError,
    NeoGeoMvsPaletteOutputMode, NeoGeoMvsPaletteRam, NeoGeoMvsSpriteScanlineControlError,
    NeoGeoMvsSpriteScanlineControls, NeoGeoMvsSpriteSource, NeoGeoMvsSpriteTileDescriptor,
    NeoGeoMvsSpriteTileDescriptorError, NeoGeoMvsVideoRegisters, NeoGeoMvsYm2610PortSnapshot,
    NeoGeoMvsZoomYTable, palette_color::MvsPaletteDecoder,
};

pub const MVS_PRODUCT_FRAME_WIDTH: usize = MVS_FIXED_LAYER_LOGICAL_WIDTH;
pub const MVS_PRODUCT_FRAME_HEIGHT: usize = 224;
pub const MVS_PRODUCT_FRAME_RGBA_BYTES: usize =
    MVS_PRODUCT_FRAME_WIDTH * MVS_PRODUCT_FRAME_HEIGHT * 4;
/// Main-CPU clocks in one MVS frame, per MAME `neogeo`: the 68000 runs at
/// 12 MHz, twice the 6 MHz pixel clock, and a frame is 384x264 pixel clocks
/// (59.19 Hz).
pub const MVS_PRODUCT_FRAME_MAIN_CYCLE_BUDGET: u64 = 2 * 384 * 264;
/// 4 MHz Z80 clocks in the same 384x264, 6 MHz pixel-clock frame.
pub const MVS_PRODUCT_FRAME_AUDIO_CYCLE_BUDGET: u32 =
    (MVS_PRODUCT_FRAME_MAIN_CYCLE_BUDGET / 3) as u32;
/// Main-CPU clocks per scanline (two per pixel clock).
const MAIN_CYCLES_PER_SCANLINE: u64 = 2 * MVS_PIXELS_PER_SCANLINE as u64;
/// Z80 clocks per scanline (4 MHz against the 12 MHz main CPU).
const AUDIO_CYCLES_PER_SCANLINE: u32 = (MAIN_CYCLES_PER_SCANLINE / 3) as u32;
/// Main-CPU clocks consumed per idle check while the 68000 waits in STOP.
const MAIN_STOP_IDLE_SLICE_CYCLES: u64 = 4;
const _: () = assert!(
    MAIN_CYCLES_PER_SCANLINE * MVS_SCANLINES_PER_FRAME as u64
        == MVS_PRODUCT_FRAME_MAIN_CYCLE_BUDGET
        && AUDIO_CYCLES_PER_SCANLINE * MVS_SCANLINES_PER_FRAME as u32
            == MVS_PRODUCT_FRAME_AUDIO_CYCLE_BUDGET
);
/// Backdrop colour: last entry of the active palette bank.
const MVS_BACKDROP_PALETTE_INDEX: usize = 0x0fff;

/// A bounded, caller-clocked MVS execution boundary.
///
/// It owns per-CPU buses and CPU state while sharing the supplied immutable
/// media and board latches. It is not a complete MVS machine and must not be
/// used as a compatibility or launch admission signal.
pub struct NeoGeoMvsExecutionProbe {
    wiring: NeoGeoMvsBoardWiring,
    main_cpu: Cpu68000Lite,
    main_bus: NeoGeoMvsMainCpuBus,
    main_cpu_reset_applied: bool,
    audio_cpu: Z80Cpu,
    audio_bus: NeoGeoMvsAudioCpuBus,
    audio_nmi_line_high: bool,
    frame: u64,
    total_main_cycles: u64,
    audio_cycle_debt: u32,
    main_cycle_debt: u64,
    pixel_clock_phase: u64,
    zoom_y: Option<Arc<NeoGeoMvsZoomYTable>>,
    framebuffer_rgba: Vec<u8>,
    watchdog: NeoGeoMvsWatchdog,
    /// Autovector entry timing (E-clock unless `LGEMU_AB_OFF=m68k-eclock`). Host
    /// configuration read at construction; not part of the save or room state.
    irq_entry: M68kIrqEntryTiming,
}

impl Clone for NeoGeoMvsExecutionProbe {
    fn clone(&self) -> Self {
        let wiring = self.wiring.fork();
        let mut main_bus = self.main_bus.clone();
        let mut audio_bus = self.audio_bus.clone();
        main_bus.rebind_wiring(wiring.clone());
        audio_bus.rebind_wiring(wiring.clone());
        Self {
            wiring,
            main_bus,
            audio_bus,
            main_cpu: self.main_cpu.clone(),
            main_cpu_reset_applied: self.main_cpu_reset_applied,
            audio_cpu: self.audio_cpu.clone(),
            audio_nmi_line_high: self.audio_nmi_line_high,
            frame: self.frame,
            total_main_cycles: self.total_main_cycles,
            audio_cycle_debt: self.audio_cycle_debt,
            main_cycle_debt: self.main_cycle_debt,
            pixel_clock_phase: self.pixel_clock_phase,
            zoom_y: self.zoom_y.clone(),
            framebuffer_rgba: self.framebuffer_rgba.clone(),
            watchdog: self.watchdog,
            irq_entry: self.irq_entry,
        }
    }
}

impl fmt::Debug for NeoGeoMvsExecutionProbe {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NeoGeoMvsExecutionProbe")
            .field("wiring", &self.wiring)
            .field("main_cpu", &self.main_cpu)
            .field("main_cpu_reset_applied", &self.main_cpu_reset_applied)
            .field("main_bus", &self.main_bus)
            .field("audio_cpu", &self.audio_cpu)
            .field("audio_bus", &self.audio_bus)
            .field("audio_nmi_line_high", &self.audio_nmi_line_high)
            .finish()
    }
}

impl NeoGeoMvsExecutionProbe {
    pub fn new(wiring: NeoGeoMvsBoardWiring) -> Result<Self, NeoGeoMvsExecutionProbeError> {
        let main_bus = wiring
            .main_cpu_bus()
            .map_err(NeoGeoMvsExecutionProbeError::MainBusInitialization)?;
        let audio_bus = wiring
            .audio_cpu_bus()
            .map_err(NeoGeoMvsExecutionProbeError::AudioBusInitialization)?;
        Ok(Self {
            wiring,
            main_cpu: Cpu68000Lite::new(0),
            main_bus,
            main_cpu_reset_applied: false,
            audio_cpu: Z80Cpu::new(),
            audio_bus,
            audio_nmi_line_high: false,
            frame: 0,
            total_main_cycles: 0,
            audio_cycle_debt: 0,
            main_cycle_debt: 0,
            pixel_clock_phase: 0,
            zoom_y: None,
            framebuffer_rgba: vec![0; MVS_PRODUCT_FRAME_RGBA_BYTES],
            watchdog: NeoGeoMvsWatchdog::default(),
            irq_entry: M68kIrqEntryTiming::from_env(),
        })
    }

    pub fn wiring(&self) -> &NeoGeoMvsBoardWiring {
        &self.wiring
    }

    /// ROM-free MVS probe for host NVRAM tests. Regions are blank synthetic
    /// images, not product firmware or copyrighted game ROMs.
    pub fn rom_free() -> Result<Self, String> {
        let media = crate::NeoGeoMvsExecutableMedia::rom_free_host_fixture()?;
        Self::new(crate::NeoGeoMvsBoardWiring::new(media)).map_err(|error| error.to_string())
    }

    pub fn sram_bytes(&self) -> &[u8] {
        self.main_bus.sram_bytes()
    }

    pub fn load_sram(&mut self, bytes: &[u8]) -> Result<(), crate::NeoGeoMvsNvramError> {
        self.main_bus.load_sram(bytes)
    }

    pub fn memory_card_bytes(&self) -> &[u8] {
        self.main_bus.memory_card_bytes()
    }

    pub fn load_memory_card(&mut self, bytes: &[u8]) -> Result<(), crate::NeoGeoMvsNvramError> {
        self.main_bus.load_memory_card(bytes)
    }

    pub fn rtc_time(&self) -> crate::NeoGeoMvsRtcTime {
        self.main_bus.rtc_time()
    }

    pub fn rtc_second_phase(&self) -> u64 {
        self.main_bus.rtc_second_phase()
    }

    pub fn set_rtc_time(
        &mut self,
        time: crate::NeoGeoMvsRtcTime,
    ) -> Result<(), crate::NeoGeoMvsNvramError> {
        self.main_bus.set_rtc_time(time)
    }

    pub fn set_rtc_datetime(
        &mut self,
        time: crate::NeoGeoMvsRtcTime,
        second_phase: u64,
    ) -> Result<(), crate::NeoGeoMvsNvramError> {
        self.main_bus.set_rtc_datetime(time, second_phase)
    }

    /// Encodes the 64 KiB SRAM, 2 KiB virtual memory card, and uPD4990A
    /// calendar as a versioned `LGNEONV1` host image.
    pub fn export_nvram(&self) -> Result<Vec<u8>, crate::NeoGeoMvsNvramError> {
        crate::export_nvram_bundle(&self.main_bus)
    }

    pub fn import_nvram(&mut self, bytes: &[u8]) -> Result<(), crate::NeoGeoMvsNvramError> {
        crate::import_nvram_bundle(&mut self.main_bus, bytes)
    }

    /// Binds caller-supplied motherboard zoom ROM (`000-lo`). Without it the
    /// renderer uses the proportional vertical-shrink table.
    pub fn bind_zoom_y_rom(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.zoom_y = Some(Arc::new(NeoGeoMvsZoomYTable::from_lo_rom(bytes)?));
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn main_cpu_mut_for_test(&mut self) -> &mut Cpu68000Lite {
        &mut self.main_cpu
    }

    pub fn main_cpu(&self) -> &Cpu68000Lite {
        &self.main_cpu
    }

    pub fn audio_cpu(&self) -> &Z80Cpu {
        &self.audio_cpu
    }

    /// Returns the bounded YM2610 write-port transaction state observed while
    /// stepping the audio CPU. It does not expose audio output or status.
    pub fn ym2610_port_snapshot(&self) -> NeoGeoMvsYm2610PortSnapshot {
        self.audio_bus.ym2610_port_snapshot()
    }

    /// Returns raw generic video-register state for the bounded fixed-layer
    /// sampler and future composition work.
    pub fn video_registers(&self) -> &NeoGeoMvsVideoRegisters {
        self.main_bus.video_registers()
    }

    /// Returns raw palette words for the bounded fixed-layer sampler and
    /// future composition work. No color conversion is implied.
    pub fn palette_ram(&self) -> &NeoGeoMvsPaletteRam {
        self.main_bus.palette_ram()
    }

    /// Samples one logical standard fixed-layer scanline from this probe's
    /// bound VRAM, palette RAM, and Q5/Q7 latch state. It returns raw palette
    /// words only; this does not compose sprites, convert colors, or advance
    /// video timing.
    pub fn sample_standard_fixed_layer_scanline(
        &self,
        logical_scanline: u16,
    ) -> Result<NeoGeoMvsFixedLayerScanline, NeoGeoMvsFixedLayerSampleError> {
        sample_standard_fixed_layer_scanline(
            &self.wiring,
            self.main_bus.video_registers(),
            self.main_bus.palette_ram(),
            logical_scanline,
        )
    }

    /// Samples one logical standard fixed-layer scanline as RGB8 using the
    /// Q0 state captured with its Q5/Q7 media and palette selections. It is
    /// still not a framebuffer, sprite compositor, or video clock.
    pub fn sample_standard_fixed_layer_rgb_scanline(
        &self,
        logical_scanline: u16,
    ) -> Result<NeoGeoMvsFixedLayerRgbScanline, NeoGeoMvsFixedLayerSampleError> {
        sample_standard_fixed_layer_rgb_scanline(
            &self.wiring,
            self.main_bus.video_registers(),
            self.main_bus.palette_ram(),
            logical_scanline,
        )
    }

    /// Samples raw controls for the selected 96-entry sprite-list bank.
    ///
    /// The caller supplies the raw 9-bit scanline value. The result does not
    /// decode sprites, compose pixels, or advance a display clock.
    pub fn sample_mvs_sprite_scanline_controls(
        &self,
        raw_scanline: u16,
    ) -> Result<NeoGeoMvsSpriteScanlineControls, NeoGeoMvsSpriteScanlineControlError> {
        sample_mvs_sprite_scanline_controls(self.main_bus.video_registers(), raw_scanline)
    }

    /// Reads one raw sprite code/attribute pair from bounded VRAM.
    ///
    /// The caller still owns scanline-to-tile mapping. This does not access
    /// C-ROM, apply animation, decode pixels, or advance a display clock.
    pub fn sample_mvs_sprite_tile_descriptor(
        &self,
        sprite_number: u16,
        tile_index: u8,
    ) -> Result<NeoGeoMvsSpriteTileDescriptor, NeoGeoMvsSpriteTileDescriptorError> {
        sample_mvs_sprite_tile_descriptor(
            self.main_bus.video_registers(),
            sprite_number,
            tile_index,
        )
    }

    /// Applies the currently selected BIOS/cartridge reset vectors. The
    /// caller chooses when this happens, so latch writes and reset sequencing
    /// remain explicit rather than becoming an implicit machine lifecycle.
    pub fn apply_main_cpu_reset(&mut self) -> Result<(), NeoGeoMvsExecutionProbeError> {
        self.main_cpu
            .apply_reset_vectors(&mut self.main_bus)
            .map_err(|reason| NeoGeoMvsExecutionProbeError::MainCpuReset { reason })?;
        self.main_cpu_reset_applied = true;
        Ok(())
    }

    /// Executes one MC68000 core step after the caller explicitly applied
    /// reset vectors. It retains the core's fail-closed terminal-fault policy.
    pub fn step_main_cpu(&mut self) -> Result<u8, NeoGeoMvsExecutionProbeError> {
        if !self.main_cpu_reset_applied {
            return Err(NeoGeoMvsExecutionProbeError::MainCpuResetRequired);
        }
        self.main_cpu
            .step(&mut self.main_bus)
            .map_err(|reason| NeoGeoMvsExecutionProbeError::MainCpuStep { reason })
    }

    /// Executes one Z80 instruction, interrupt entry, or HALT refresh cycle.
    ///
    /// Before and after the bounded CPU action, the probe samples the shared
    /// command-pending and NMI-gate latches. A sampled low-to-high transition
    /// queues one NMI for the Z80 core, so a transition caused by the current
    /// instruction can enter on the caller's next step. This is not a clock,
    /// scheduler for the main CPU; YM2610 timer IRQ and chip clocks advance
    /// from the actual Z80 instruction duration.
    pub fn step_audio_cpu(&mut self) -> Result<Z80Step, NeoGeoMvsExecutionProbeError> {
        self.observe_audio_nmi_line();
        self.audio_cpu.state_mut().maskable_interrupt_pending = self.audio_bus.sound_irq();
        let step = self.audio_cpu.step(&mut self.audio_bus).map_err(|error| {
            NeoGeoMvsExecutionProbeError::AudioCpuStep {
                reason: error.to_string(),
            }
        })?;
        self.audio_bus.advance_sound(step.t_states);
        self.observe_audio_nmi_line();
        Ok(step)
    }

    pub const fn frame(&self) -> u64 {
        self.frame
    }

    pub const fn total_main_cycles(&self) -> u64 {
        self.total_main_cycles
    }

    pub fn framebuffer_rgba(&self) -> &[u8] {
        &self.framebuffer_rgba
    }

    #[cfg(test)]
    pub(crate) fn debug_ym2610_registers(&self) -> &[u8; 512] {
        self.audio_bus.debug_ym2610_registers()
    }

    pub fn drain_audio_samples(&mut self) -> Vec<f32> {
        self.audio_bus.drain_audio_samples()
    }

    /// Advances one MVS frame of 264 scanlines.
    ///
    /// Each scanline runs 256 Z80 clocks and 768 main-CPU clocks; the LSPC
    /// display timer advances with every main-CPU instruction, IRQ1 asserts
    /// at the first vblank line, and asserted LSPC interrupts are delivered
    /// to the 68000 before each instruction. Visible lines 16..240 are
    /// composed (backdrop, sprites, fixed layer) at the start of each line.
    pub fn run_frame(
        &mut self,
    ) -> Result<NeoGeoMvsExecutionFrameSummary, NeoGeoMvsExecutionProbeError> {
        self.run_frame_inner(true)
    }

    /// Advances one frame exactly as [`Self::run_frame`] but composes no scanline: CPU, LSPC,
    /// IRQ and audio timing are identical and the framebuffer keeps its previous pixels. The
    /// scanline composer only reads VRAM and palette RAM, so the machine state after this frame
    /// equals the rendered frame's state except for the framebuffer. Rollback re-simulation
    /// uses it for corrected frames that are never presented.
    pub fn run_frame_without_presentation(
        &mut self,
    ) -> Result<NeoGeoMvsExecutionFrameSummary, NeoGeoMvsExecutionProbeError> {
        self.run_frame_inner(false)
    }

    fn run_frame_inner(
        &mut self,
        present: bool,
    ) -> Result<NeoGeoMvsExecutionFrameSummary, NeoGeoMvsExecutionProbeError> {
        if !self.main_cpu_reset_applied {
            return Err(NeoGeoMvsExecutionProbeError::MainCpuResetRequired);
        }
        let mut audio_steps = 0_u32;
        let mut main_cycles = 0_u64;
        for scanline in 0..MVS_SCANLINES_PER_FRAME {
            let lspc = self.main_bus.video_registers_mut().lspc_mut();
            lspc.set_scanline(scanline);
            if scanline == MVS_VBLANK_START_SCANLINE {
                lspc.enter_vblank();
                let kicked = self.main_bus.take_watchdog_kick();
                if self.watchdog.on_vblank(kicked) {
                    self.watchdog_soft_reset()?;
                }
            }
            if present
                && (MVS_FIRST_VISIBLE_SCANLINE..MVS_VBLANK_START_SCANLINE).contains(&scanline)
            {
                self.render_scanline(scanline)?;
            }
            // Carry each slice's overrun so guest code cannot change pitch.
            while self.audio_cycle_debt < AUDIO_CYCLES_PER_SCANLINE {
                self.audio_cycle_debt += u32::from(self.step_audio_cpu()?.t_states);
                audio_steps = audio_steps.saturating_add(1);
            }
            self.audio_cycle_debt -= AUDIO_CYCLES_PER_SCANLINE;
            while self.main_cycle_debt < MAIN_CYCLES_PER_SCANLINE {
                let now = self.total_main_cycles.saturating_add(main_cycles);
                let cycles = self.step_main_cpu_with_interrupts(now)?;
                self.main_bus.advance_devices(cycles);
                self.main_cycle_debt += cycles;
                main_cycles = main_cycles.saturating_add(cycles);
            }
            self.main_cycle_debt -= MAIN_CYCLES_PER_SCANLINE;
        }
        self.total_main_cycles = self.total_main_cycles.saturating_add(main_cycles);
        self.frame = self.frame.saturating_add(1);
        Ok(NeoGeoMvsExecutionFrameSummary {
            frame: self.frame,
            main_cycles,
            audio_steps,
            total_main_cycles: self.total_main_cycles,
            program_counter: self.main_cpu.pc,
        })
    }

    /// Watchdog-triggered board reset: latches and the YM2610 return to reset
    /// state, both CPUs restart from their reset vectors (BIOS vectors, since
    /// the HC259 cleared), and RAM/save RAM/VRAM persist.
    fn watchdog_soft_reset(&mut self) -> Result<(), NeoGeoMvsExecutionProbeError> {
        self.wiring.soft_reset_latches();
        self.audio_bus.reset_sound_chip();
        self.audio_cpu.reset();
        self.audio_nmi_line_high = false;
        self.apply_main_cpu_reset()
    }

    /// Delivers the highest asserted LSPC interrupt (if the 68000 mask allows
    /// it), executes one instruction, and advances the display timer.
    /// `now` is the absolute main-CPU cycle; it sets the E-clock phase of the
    /// IRQ acknowledge. LSPC interrupts are VPA autovectors (MAME `neogeo` keeps
    /// the default autovector CPU space; 120/120 mslug entries match the formula).
    fn step_main_cpu_with_interrupts(
        &mut self,
        now: u64,
    ) -> Result<u64, NeoGeoMvsExecutionProbeError> {
        let level = self.main_bus.video_registers().lspc().pending_irq_level();
        let mut cycles = 0_u64;
        if level != 0 {
            let taken = self
                .main_cpu
                .wake_stop_with_irq(&mut self.main_bus, level)
                .map_err(|reason| NeoGeoMvsExecutionProbeError::MainCpuStep { reason })?;
            if taken {
                cycles += self.irq_entry.entry_cycles(now);
            }
        }
        if self.main_cpu_waiting_in_stop(level) {
            // MC68000 STOP: no instruction runs until an interrupt above the
            // SR mask (or level 7) arrives, but the clock and LSPC keep
            // running. Idle in short slices so a mid-line display-timer IRQ
            // is still taken within a few clocks of being raised.
            cycles += MAIN_STOP_IDLE_SLICE_CYCLES;
        } else {
            cycles += u64::from(self.step_main_cpu()?).max(1);
        }
        let clocks = self.pixel_clock_phase + cycles;
        self.pixel_clock_phase = clocks & 1;
        self.main_bus
            .video_registers_mut()
            .lspc_mut()
            .advance_pixels(clocks >> 1);
        Ok(cycles)
    }

    /// The 68000 executed STOP (`halt_requested`) and `level` is not an
    /// interrupt it would accept under the current SR mask.
    fn main_cpu_waiting_in_stop(&self, level: u8) -> bool {
        use lgemu_m68k::M68kBus;
        if !self.main_bus.halt_requested() {
            return false;
        }
        let mask = ((self.main_cpu.sr >> 8) & 7) as u8;
        !(level == 7 || level > mask)
    }

    fn render_scanline(&mut self, scanline: u16) -> Result<(), NeoGeoMvsExecutionProbeError> {
        if self.framebuffer_rgba.len() != MVS_PRODUCT_FRAME_RGBA_BYTES {
            self.framebuffer_rgba = vec![0; MVS_PRODUCT_FRAME_RGBA_BYTES];
        }
        let control = self.wiring.system_control_snapshot();
        let output_mode = if control.screen_shadow_enabled {
            NeoGeoMvsPaletteOutputMode::ScreenShadow
        } else {
            NeoGeoMvsPaletteOutputMode::Normal
        };
        let bank = usize::from(control.palette_bank);
        let video = self.main_bus.video_registers();
        let palette = self.main_bus.palette_ram();
        let mut sprites = [0_u16; MVS_SPRITE_LINE_WIDTH];
        if let Some(sprite_rom) = self
            .wiring
            .media()
            .cartridge()
            .region_bytes(NeoGeoMvsCartridgeRegion::Sprites)
        {
            let lspc = video.lspc();
            NeoGeoMvsSpriteSource {
                video,
                sprite_rom,
                zoom_y: self
                    .zoom_y
                    .as_deref()
                    .unwrap_or_else(|| NeoGeoMvsZoomYTable::proportional()),
                auto_animation: (!lspc.auto_animation_disabled())
                    .then(|| lspc.auto_animation_counter()),
            }
            .render_line(scanline, &mut sprites);
        }
        let fixed =
            sample_standard_fixed_layer_rgb_scanline(&self.wiring, video, palette, scanline)
                .map_err(|source| NeoGeoMvsExecutionProbeError::FixedLayerSample { source })?;
        let y = usize::from(scanline - MVS_FIRST_VISIBLE_SCANLINE);
        let row_start = y * MVS_PRODUCT_FRAME_WIDTH * 4;
        let row = &mut self.framebuffer_rgba[row_start..row_start + MVS_PRODUCT_FRAME_WIDTH * 4];
        let bank_words = palette.bank_words(bank);
        let decoder = MvsPaletteDecoder::new(output_mode);
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let rgb = match fixed[x] {
                Some(rgb) => rgb,
                None => {
                    let index = match sprites[x] {
                        0 => MVS_BACKDROP_PALETTE_INDEX,
                        pen => usize::from(pen),
                    };
                    let word = bank_words
                        .and_then(|words| words.get(index).copied())
                        .ok_or(NeoGeoMvsExecutionProbeError::PaletteWordUnavailable {
                            bank,
                            index,
                        })?;
                    decoder.decode(word)
                }
            };
            *pixel = [rgb.red, rgb.green, rgb.blue, 0xff];
        }
        Ok(())
    }

    fn observe_audio_nmi_line(&mut self) {
        let sound_command = self.wiring.sound_command_snapshot();
        let line_high = sound_command.pending && sound_command.audio_nmi_enabled;
        if line_high && !self.audio_nmi_line_high {
            self.audio_cpu.request_non_maskable_interrupt();
        }
        self.audio_nmi_line_high = line_high;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeoGeoMvsExecutionFrameSummary {
    pub frame: u64,
    pub main_cycles: u64,
    pub audio_steps: u32,
    pub total_main_cycles: u64,
    pub program_counter: u32,
}

/// Failure while constructing or executing the bounded MVS CPU probe.
#[derive(Debug)]
pub enum NeoGeoMvsExecutionProbeError {
    FixedLayerSample {
        source: NeoGeoMvsFixedLayerSampleError,
    },
    MainBusInitialization(NeoGeoMvsMainCpuBusError),
    AudioBusInitialization(NeoGeoMvsAudioCpuBusError),
    MainCpuResetRequired,
    MainCpuReset {
        reason: String,
    },
    MainCpuStep {
        reason: String,
    },
    AudioCpuStep {
        reason: String,
    },
    PaletteWordUnavailable {
        bank: usize,
        index: usize,
    },
}

impl fmt::Display for NeoGeoMvsExecutionProbeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FixedLayerSample { source } => {
                write!(formatter, "fixed-layer sample failed: {source}")
            }
            Self::MainBusInitialization(error) => {
                write!(formatter, "cannot construct MVS main-CPU bus: {error}")
            }
            Self::AudioBusInitialization(error) => {
                write!(formatter, "cannot construct MVS audio-CPU bus: {error}")
            }
            Self::MainCpuResetRequired => formatter.write_str(
                "MVS execution probe requires explicit main-CPU reset-vector application before stepping",
            ),
            Self::MainCpuReset { reason } => {
                write!(formatter, "MVS main-CPU reset-vector application failed: {reason}")
            }
            Self::MainCpuStep { reason } => {
                write!(formatter, "MVS main-CPU execution step failed: {reason}")
            }
            Self::AudioCpuStep { reason } => {
                write!(formatter, "MVS audio-CPU execution step failed: {reason}")
            }
            Self::PaletteWordUnavailable { bank, index } => {
                write!(formatter, "MVS palette bank {bank} has no word at {index:#x}")
            }
        }
    }
}

impl std::error::Error for NeoGeoMvsExecutionProbeError {}

#[cfg(test)]
mod tests {
    use lgemu_m68k::M68kBus;
    use lgemu_z80::{Z80Prefix, Z80StepKind};

    use super::NeoGeoMvsExecutionProbe;
    use crate::{
        MVS_AUDIO_BIOS_VISIBLE_BYTES, MVS_MAIN_BIOS_VISIBLE_BYTES,
        MVS_MAIN_CPU_AUDIO_COMMAND_START_ADDRESS, MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS,
        MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS, NeoGeoMvsBoardWiring, NeoGeoMvsExecutableMedia,
        NeoGeoMvsYm2610DataWrite,
    };

    #[test]
    fn explicit_reset_then_single_steps_bind_both_cpu_cores_without_a_scheduler() {
        let mut main_bios = vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES];
        main_bios[0..4].copy_from_slice(&0x0010_0000_u32.to_be_bytes());
        main_bios[4..8]
            .copy_from_slice(&(MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS + 0x80).to_be_bytes());
        main_bios[0x80..0x82].copy_from_slice(&0x4e71_u16.to_be_bytes());
        let mut audio_program = vec![0; 0x01_0000];
        audio_program[0] = 0x00;
        let media = NeoGeoMvsExecutableMedia::synthetic(
            vec![0; 0x10_0000],
            audio_program,
            main_bios,
            vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
        )
        .unwrap();
        let wiring = NeoGeoMvsBoardWiring::new(media);
        let mut probe = NeoGeoMvsExecutionProbe::new(wiring).unwrap();

        assert!(
            probe
                .sample_standard_fixed_layer_scanline(0)
                .unwrap()
                .into_iter()
                .all(|pixel| pixel.is_none())
        );
        assert!(
            probe
                .sample_standard_fixed_layer_rgb_scanline(0)
                .unwrap()
                .into_iter()
                .all(|pixel| pixel.is_none())
        );
        assert!(probe.sample_standard_fixed_layer_scanline(256).is_err());

        assert!(
            probe
                .step_main_cpu()
                .unwrap_err()
                .to_string()
                .contains("explicit")
        );
        probe.apply_main_cpu_reset().unwrap();
        assert_eq!(
            probe.main_cpu().pc,
            MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS + 0x80
        );
        assert_eq!(probe.step_main_cpu().unwrap(), 4);
        assert_eq!(
            probe.main_cpu().pc,
            MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS + 0x82
        );

        let audio_step = probe.step_audio_cpu().unwrap();
        assert_eq!(audio_step.t_states, 4);
        assert_eq!(
            audio_step.kind,
            Z80StepKind::Instruction {
                prefix: Z80Prefix::None,
                opcode: 0x00,
            }
        );
        assert_eq!(probe.audio_cpu().state().pc, 1);
    }

    #[test]
    fn z80_steps_reach_the_bounded_ym2610_write_window_without_an_audio_scheduler() {
        let mut audio_program = vec![0; 0x01_0000];
        audio_program[..8].copy_from_slice(&[
            0x3e, 0x2d, // LD A, 0x2d
            0xd3, 0x04, // OUT (0x04), A
            0x3e, 0xaa, // LD A, 0xaa
            0xd3, 0x05, // OUT (0x05), A
        ]);
        let media = NeoGeoMvsExecutableMedia::synthetic(
            vec![0; 0x10_0000],
            audio_program,
            vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES],
            vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
        )
        .unwrap();
        let mut probe = NeoGeoMvsExecutionProbe::new(NeoGeoMvsBoardWiring::new(media)).unwrap();

        for _ in 0..4 {
            probe.step_audio_cpu().unwrap();
        }

        assert_eq!(
            probe.ym2610_port_snapshot().last_data_write,
            Some(NeoGeoMvsYm2610DataWrite {
                register: 0x002d,
                value: 0xaa,
            })
        );
    }

    #[test]
    fn probe_samples_raw_sprite_controls_from_main_bus_vram_without_a_display_clock() {
        let media = NeoGeoMvsExecutableMedia::synthetic(
            vec![0; 0x10_0000],
            vec![0; 0x01_0000],
            vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES],
            vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
        )
        .unwrap();
        let mut probe = NeoGeoMvsExecutionProbe::new(NeoGeoMvsBoardWiring::new(media)).unwrap();
        write_probe_vram_word(&mut probe, 0x8600, 1);
        write_probe_vram_word(&mut probe, 0x8201, 0xf803);
        write_probe_vram_word(&mut probe, 0x8401, 0x0900);
        write_probe_vram_word(&mut probe, 0x8001, 0x0b07);
        write_probe_vram_word(&mut probe, 0x0040, 0x5678);
        write_probe_vram_word(&mut probe, 0x0041, 0x12ff);

        let controls = probe.sample_mvs_sprite_scanline_controls(0).unwrap();
        assert_eq!(controls[0].sprite_number, 1);
        assert_eq!(controls[0].x, 0x0012);
        assert_eq!(controls[0].y, 0x0010);
        assert_eq!(controls[0].rows, 3);
        assert_eq!(controls[0].zoom_x, 0x0b);
        assert_eq!(controls[0].zoom_y, 0x07);

        let tile = probe.sample_mvs_sprite_tile_descriptor(1, 0).unwrap();
        assert_eq!(tile.non_animated_tile_code, 0x0f_5678);
        assert_eq!(tile.palette_group, 0x12);
        assert!(tile.horizontal_flip);
        assert!(tile.vertical_flip);
    }

    #[test]
    fn sound_command_nmi_edges_enter_the_z80_only_at_explicit_step_boundaries() {
        let mut audio_program = vec![0; 0x01_0000];
        audio_program[..4].copy_from_slice(&[
            0x3e, 0x00, // LD A, 0x00
            0xd3, 0x08, // OUT (0x08), A: enable the NMI gate
        ]);
        audio_program[0x66..0x69].copy_from_slice(&[
            0x00, // NOP: a held NMI line must not re-enter repeatedly
            0xdb, 0x00, // IN A, (0x00): reading the latch acknowledges it
        ]);
        let media = NeoGeoMvsExecutableMedia::synthetic(
            vec![0; 0x10_0000],
            audio_program,
            vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES],
            vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
        )
        .unwrap();
        let wiring = NeoGeoMvsBoardWiring::new(media);
        let mut main_bus = wiring.main_cpu_bus().unwrap();
        M68kBus::write16(
            &mut main_bus,
            MVS_MAIN_CPU_AUDIO_COMMAND_START_ADDRESS,
            0x5a00, // the command byte rides the upper lane
        )
        .unwrap();
        let mut probe = NeoGeoMvsExecutionProbe::new(wiring.clone()).unwrap();

        probe.step_audio_cpu().unwrap();
        probe.step_audio_cpu().unwrap();
        let first_nmi = probe.step_audio_cpu().unwrap();
        assert_eq!(first_nmi.kind, Z80StepKind::NonMaskableInterrupt);
        assert_eq!(first_nmi.t_states, 11);
        assert_eq!(probe.audio_cpu().state().pc, 0x0066);

        let handler_step = probe.step_audio_cpu().unwrap();
        assert_eq!(
            handler_step.kind,
            Z80StepKind::Instruction {
                prefix: Z80Prefix::None,
                opcode: 0x00,
            }
        );
        probe.step_audio_cpu().unwrap();
        assert!(!wiring.sound_command_snapshot().pending);
        assert_eq!(probe.audio_cpu().state().registers.a, 0x5a);

        M68kBus::write16(
            &mut main_bus,
            MVS_MAIN_CPU_AUDIO_COMMAND_START_ADDRESS,
            0x005b,
        )
        .unwrap();
        let second_nmi = probe.step_audio_cpu().unwrap();
        assert_eq!(second_nmi.kind, Z80StepKind::NonMaskableInterrupt);
    }

    fn write_probe_vram_word(probe: &mut NeoGeoMvsExecutionProbe, word: u16, value: u16) {
        M68kBus::write16(
            &mut probe.main_bus,
            MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS,
            word,
        )
        .unwrap();
        M68kBus::write16(
            &mut probe.main_bus,
            MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 2,
            value,
        )
        .unwrap();
    }

    #[test]
    fn run_frame_advances_and_publishes_rgba() {
        let mut main_bios = vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES];
        main_bios[0..4].copy_from_slice(&0x0010_0000_u32.to_be_bytes());
        main_bios[4..8]
            .copy_from_slice(&(MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS + 0x80).to_be_bytes());
        // Fill a NOP sled ending in BRA.S to the sled head so the cycle budget stays in BIOS.
        let mut offset = 0x80_usize;
        while offset + 4 <= MVS_MAIN_BIOS_VISIBLE_BYTES {
            main_bios[offset..offset + 2].copy_from_slice(&0x4e71_u16.to_be_bytes());
            offset += 2;
        }
        let loop_at = 0x80_usize;
        let bra_at = MVS_MAIN_BIOS_VISIBLE_BYTES - 2;
        let disp = (loop_at as i32 - (bra_at as i32 + 2)) as i8;
        main_bios[bra_at] = 0x60; // BRA.S
        main_bios[bra_at + 1] = disp as u8;
        let mut audio_program = vec![0; 0x01_0000];
        // Z80 JR $-2 busy loop.
        audio_program[0] = 0x18;
        audio_program[1] = 0xfe;
        let media = NeoGeoMvsExecutableMedia::synthetic(
            vec![0; 0x10_0000],
            audio_program,
            main_bios,
            vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
        )
        .unwrap();
        let wiring = NeoGeoMvsBoardWiring::new(media);
        let mut probe = NeoGeoMvsExecutionProbe::new(wiring).unwrap();
        probe.apply_main_cpu_reset().unwrap();
        let summary = probe.run_frame().unwrap();
        assert_eq!(summary.frame, 1);
        assert!(summary.main_cycles > 0);
        // JR -2 takes twelve clocks; the former 8,000-instruction policy
        // advanced a different amount of time depending on guest code.
        assert_eq!(
            summary.audio_steps * 12,
            super::MVS_PRODUCT_FRAME_AUDIO_CYCLE_BUDGET
        );
        let samples = probe.drain_audio_samples();
        assert_eq!(
            samples.len(),
            (u64::from(super::MVS_PRODUCT_FRAME_AUDIO_CYCLE_BUDGET) * 44_100 / 4_000_000) as usize
                * 2
        );
        assert_eq!(
            probe.framebuffer_rgba().len(),
            super::MVS_PRODUCT_FRAME_RGBA_BYTES
        );
        assert_eq!(probe.frame(), 1);
    }
}
