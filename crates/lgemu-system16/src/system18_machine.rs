//! Sega System 18 board loop (MAME `segas18.cpp` `system18`): 68000 @ 10 MHz
//! on [`System18MainBus`], Z80 sound board @ 8 MHz, 262-line 57.23 Hz screen
//! with `irq4_line_hold` at VBLANK (line 224). The Z80 catches up at the end
//! of every scanline. The frame is rendered at VBLANK start (line 224) from
//! the scroll registers latched on line 261 ([`crate::system18_video`]),
//! with MAME `update_partial` splits for mid-frame scroll/bank/flip writes;
//! mono audio is drained once per frame at [`crate::SYSTEM16_AUDIO_SAMPLE_RATE`].

use std::sync::Arc;

use langameos_codec::ArtifactFormat;
use lgemu_m68k::{Cpu68000Lite, M68kBus, M68kIrqEntryTiming};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::System16Error;
use crate::input::{CoinMechanisms, System16FrameInput};
use crate::media::System16ProductMedia;
use crate::system18_bus::{SYSTEM18_MAX_BUS_STATE_BYTES, System18MainBus, System18PartialUpdate};
use crate::system18_video::{System18Video, System18VideoInputs};
use crate::video::{SCREEN_HEIGHT, SCREEN_WIDTH};

const TOTAL_LINES: u64 = 262;
const VBLANK_LINE: u64 = 224;
/// MAME `tilemap_16b_latch_values` timer.
const SCROLL_LATCH_LINE: u64 = 261;
/// 44.1 kHz / 57.23 Hz, in samples per frame x 100.
const AUDIO_SAMPLES_X100: u64 = 4_410_000;
const VBLANK_IRQ_LEVEL: u8 = 4;
/// 10 MHz / 57.23 Hz and 8 MHz / 57.23 Hz, in clocks per frame x 100.
const MAIN_CLOCKS_X100: u64 = 1_000_000_000;
const SOUND_CLOCKS_X100: u64 = 800_000_000;
const REFRESH_X100: u64 = 5723;
/// MAME's screen starts at vpos 224: lines 224..261 run before frame 0's line 0.
const POWER_ON_LINES: u64 = TOTAL_LINES - VBLANK_LINE;
/// Write-log entry: (line, cycle in line at instruction start, address, data, mask).
pub type WriteLogEntry = (u64, u64, u32, u16, u16);
const FRAME_STEP_CAP: u32 = 100_000;
const MAX_MACHINE_STATE_BYTES: usize = SYSTEM18_MAX_BUS_STATE_BYTES + 4096;
const FORMAT: ArtifactFormat = ArtifactFormat::new(*b"LGS18M01", 3, MAX_MACHINE_STATE_BYTES);

/// Per-run counters and the board-state digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct System18Summary {
    pub frames: u64,
    pub main_pc: u32,
    pub sound_pc: u16,
    pub main_cycles: u64,
    pub sound_t_states: u64,
    pub vblank_irqs_taken: u64,
    pub sound_commands: u64,
    pub palette_nonzero: usize,
    pub main_fault: Option<String>,
    pub sound_fault: Option<String>,
    /// Rendered frames with `vdp_enable` / `grayscale` set.
    pub vdp_enabled_frames: u64,
    pub grayscale_frames: u64,
    /// SHA-256 of work, tile, text, sprite and palette RAM and Z80 RAM.
    pub state_digest: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Core {
    media_digest: [u8; 32],
    coins: CoinMechanisms,
    cpu: Cpu68000Lite,
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, u8, SYSTEM18_MAX_BUS_STATE_BYTES>"
    )]
    bus_state: Vec<u8>,
    frame: u64,
    main_cycles: u64,
    main_frame_phase: u64,
    sound_frame_phase: u64,
    vblank_pending: bool,
    vblank_irqs_taken: u64,
    sound_commands: u64,
    main_fault: Option<String>,
    video: System18Video,
    audio_phase: u64,
    vdp_enabled_frames: u64,
    grayscale_frames: u64,
}

/// Runnable System 18 board. ROM images are shared across rollback copies.
#[derive(Clone)]
pub struct System18Machine {
    media_digest: [u8; 32],
    coins: CoinMechanisms,
    first_coin_on_d7: bool,
    cpu: Cpu68000Lite,
    bus: System18MainBus,
    frame: u64,
    main_cycles: u64,
    main_frame_phase: u64,
    sound_frame_phase: u64,
    vblank_pending: bool,
    vblank_irqs_taken: u64,
    sound_commands: u64,
    main_fault: Option<String>,
    tile_rom: Arc<[u8]>,
    sprite_rom: Arc<[u8]>,
    video: System18Video,
    framebuffer: Vec<u8>,
    /// Rows of the frame in progress already drawn by partial updates.
    rendered_rows: usize,
    audio: Vec<f32>,
    /// Evidence tap: (line, cycle in line at instruction start, address, data, mask).
    write_log: Option<Vec<WriteLogEntry>>,
    /// Evidence tap: (cumulative main cycles at step start, PC or `u32::MAX`
    /// for an accepted IRQ, opcode word).
    cpu_trace: Option<Vec<(u64, u32, u16)>>,
    /// Cumulative main cycles at the start of the current step (E-clock phase
    /// of an IRQ acknowledge, and the trace).
    trace_base: u64,
    /// Autovector entry timing (E-clock unless `LGEMU_AB_OFF=m68k-eclock`).
    /// Host configuration, read at construction; not part of the save format.
    irq_entry: M68kIrqEntryTiming,
    audio_phase: u64,
    vdp_enabled_frames: u64,
    grayscale_frames: u64,
}

impl System18Machine {
    pub fn new(media: &System16ProductMedia) -> Result<Self, System16Error> {
        let set = media
            .system18_spec()
            .ok_or_else(|| System16Error::UnsupportedLayout {
                layout_id: media.layout_id.clone(),
            })?;
        let mut bus = System18MainBus::new(
            set.board,
            Arc::from(media.program_rom()),
            media.tile_rom().len(),
            media.sprite_rom().len(),
        );
        if !media.fd1094_key.is_empty() {
            bus.attach_fd1094(&media.fd1094_key);
        }
        bus.set_defer_sound_commands(true);
        bus.set_sound_rom(Arc::from(media.sound_rom()))
            .map_err(|reason| System16Error::MainCpuReset { reason })?;
        bus.set_dip_switches(media.dip_switches);
        let mut cpu = Cpu68000Lite::new(0);
        cpu.apply_reset_vectors(&mut bus)
            .map_err(|reason| System16Error::MainCpuReset { reason })?;
        let mut digest = Sha256::new();
        digest.update(b"Lunet.System18.media.1");
        digest.update(crate::execution_probe::media_digest(media));
        digest.update(&media.fd1094_key);
        Ok(Self {
            media_digest: digest.finalize().into(),
            coins: CoinMechanisms::default(),
            first_coin_on_d7: set.first_coin_on_d7,
            cpu,
            bus,
            frame: 0,
            main_cycles: 0,
            main_frame_phase: 0,
            sound_frame_phase: 0,
            vblank_pending: false,
            vblank_irqs_taken: 0,
            sound_commands: 0,
            main_fault: None,
            tile_rom: Arc::from(media.tile_rom()),
            sprite_rom: Arc::from(media.sprite_rom()),
            video: System18Video::new(),
            framebuffer: vec![0; SCREEN_WIDTH * SCREEN_HEIGHT * 4],
            rendered_rows: 0,
            write_log: None,
            cpu_trace: None,
            trace_base: 0,
            irq_entry: M68kIrqEntryTiming::from_env(),
            audio: Vec::new(),
            audio_phase: 0,
            vdp_enabled_frames: 0,
            grayscale_frames: 0,
        })
    }

    pub fn bus(&self) -> &System18MainBus {
        &self.bus
    }

    fn frame_budget(phase: &mut u64, clocks_x100: u64) -> u64 {
        *phase += clocks_x100;
        let whole = *phase / REFRESH_X100;
        *phase %= REFRESH_X100;
        whole
    }

    /// Clocks granted by the end of frame `frames` for a `clocks_x100` source:
    /// MAME's screen powers on at vpos 224 (`vblank_start_time` 0), so frame 0
    /// also runs lines 224..261 before line 0.
    fn granted(frames: u64, clocks_x100: u64) -> u64 {
        if frames == 0 {
            return 0;
        }
        // Multiplying in u64 wraps after roughly two weeks of continuous play.
        let lines = u128::from(frames) * u128::from(TOTAL_LINES) + u128::from(POWER_ON_LINES);
        (lines * u128::from(clocks_x100) / u128::from(TOTAL_LINES * REFRESH_X100)) as u64
    }

    /// One 262-line frame; frame 0 is preceded by the power-on lines 224..261
    /// (no VBLANK there: MAME's first `irq4_line_hold` is at t = one frame).
    pub fn run_frame(&mut self) {
        self.advance_frame(System16FrameInput::default());
    }

    fn advance_frame(&mut self, input: System16FrameInput) {
        let mut ports = self.coins.system18_ports(&input);
        if self.first_coin_on_d7 {
            // Three-seat cabinets wire slot 1 to D7 and slot 3 to D0.
            // Lunet uses the first two seats and keeps the third released.
            ports.service = (ports.service & 0x7e) | ((ports.service & 1) << 7) | 1;
        }
        self.bus.latch_panel(ports);
        // The phases stay in the save format; the budgets are pure functions of
        // the frame count, so the last instruction's overshoot carries statelessly.
        Self::frame_budget(&mut self.main_frame_phase, MAIN_CLOCKS_X100);
        Self::frame_budget(&mut self.sound_frame_phase, SOUND_CLOCKS_X100);
        Self::frame_budget(&mut self.audio_phase, AUDIO_SAMPLES_X100);
        let next = self.frame + 1;
        let granted = Self::granted(self.frame, MAIN_CLOCKS_X100);
        let main_budget = Self::granted(next, MAIN_CLOCKS_X100) - granted;
        let sound_budget =
            Self::granted(next, SOUND_CLOCKS_X100) - Self::granted(self.frame, SOUND_CLOCKS_X100);
        let samples =
            Self::granted(next, AUDIO_SAMPLES_X100) - Self::granted(self.frame, AUDIO_SAMPLES_X100);
        let pre = if self.frame == 0 { POWER_ON_LINES } else { 0 };
        let total = TOTAL_LINES + pre;
        let carried = self.main_cycles.saturating_sub(granted);
        let mut cycles = carried;
        let mut sound_done = 0_u64;
        let mut steps = 0_u32;
        // `first_scanline_tick`: `reset_partial_updates`.
        self.rendered_rows = 0;
        for slot in 0..total {
            let line = (slot + TOTAL_LINES - pre) % TOTAL_LINES;
            self.bus.set_raster(line as i32, 0);
            self.bus.vdp_mut().scanline(line as i32);
            if line == VBLANK_LINE && slot >= pre {
                self.render();
                self.vblank_pending = true;
            }
            if line == SCROLL_LATCH_LINE {
                self.video.latch_scroll_registers(self.bus.text_ram());
            }
            let line_start = main_budget * slot / total;
            let line_end = main_budget * (slot + 1) / total;
            while cycles < line_end {
                if steps >= FRAME_STEP_CAP && self.main_fault.is_none() {
                    self.main_fault = Some(format!(
                        "System 18 instruction limit at {:06x}",
                        self.cpu.pc
                    ));
                }
                if self.main_fault.is_some() {
                    cycles = line_end;
                    break;
                }
                steps += 1;
                let before = cycles;
                let irqs = self.vblank_irqs_taken;
                // The board's 342-dot screen drives the alternate VDP clock.
                let dot = 342 * (before - line_start) / (line_end - line_start);
                self.bus.set_raster(line as i32, dot as u16);
                self.trace_base = granted + before - carried;
                cycles += self.step_main(line_end - cycles);
                // VDP interrupt timers run at 15 MHz / 4, relative to 10 MHz 68k.
                let ticks = (cycles * 3 / 8) - (before * 3 / 8);
                self.bus.vdp_mut().advance_ticks(ticks as u32);
                if let Some(log) = self.write_log.as_mut() {
                    if self.vblank_irqs_taken != irqs {
                        // Pseudo entry: VBLANK IRQ acknowledged by this step.
                        log.push((
                            line,
                            before - line_start,
                            u32::MAX,
                            u16::from(VBLANK_IRQ_LEVEL),
                            0,
                        ));
                    }
                    for (address, data, mask) in self.bus.take_write_log() {
                        log.push((line, before - line_start, address, data, mask));
                    }
                }
                if let Some(command) = self.bus.take_deferred_sound_command() {
                    // `synchronize`: the Z80 runs up to the write, then sees PBF.
                    let sound_now = sound_budget * cycles / main_budget.max(1);
                    self.bus
                        .sound_mut()
                        .run(sound_now.saturating_sub(sound_done));
                    sound_done = sound_done.max(sound_now);
                    self.bus.sound_mut().write_command(command);
                }
                self.flush_video_writes();
            }
            let sound_end = sound_budget * (slot + 1) / total;
            self.bus
                .sound_mut()
                .run(sound_end.saturating_sub(sound_done));
            sound_done = sound_done.max(sound_end);
        }
        self.main_cycles += cycles - carried;
        self.frame += 1;
        self.audio.clear();
        self.audio.resize(samples as usize, 0.0);
        self.bus.sound_mut().take_audio(&mut self.audio);
        if pre > 0 {
            // The power-on lines' audio is drained (the chips are silent then)
            // so frame 0 hands out one frame of samples like every other frame.
            let frame_samples = (AUDIO_SAMPLES_X100 / REFRESH_X100) as usize;
            let skip = self.audio.len().saturating_sub(frame_samples);
            self.audio.drain(..skip);
        }
    }

    /// MAME `screen_update` at VBLANK start: the rows no partial update drew.
    fn render(&mut self) {
        if self.bus.vdp_enable() {
            self.vdp_enabled_frames += 1;
        }
        if self.bus.grayscale() {
            self.grayscale_frames += 1;
        }
        self.render_rows(None, SCREEN_HEIGHT);
    }

    /// Draws the rows the last instruction's video writes made stale from the
    /// pre-write state: through its line for an `update_partial(vpos)` trigger,
    /// above it for the per-scanline `update_partial(vpos - 1)`.
    fn flush_video_writes(&mut self) {
        let partial = self.bus.take_partial_update();
        let split = self.bus.take_line_split();
        let mut undo = self.bus.take_video_undo();
        let end = match (&partial, split) {
            (Some(partial), _) => partial.line + 1,
            (None, Some(line)) => line,
            (None, None) => return,
        };
        if end <= self.rendered_rows {
            return;
        }
        self.bus.swap_video_undo(&mut undo, true);
        self.render_rows(partial.as_ref(), end);
        self.bus.swap_video_undo(&mut undo, false);
    }

    /// MAME `update_partial`: draws rows `rendered_rows..end` from the live
    /// board state, or from `partial`'s pre-write video state.
    fn render_rows(&mut self, partial: Option<&System18PartialUpdate>, end: usize) {
        let start = self.rendered_rows;
        let end = end.min(SCREEN_HEIGHT);
        if end <= start {
            return;
        }
        let bus = &self.bus;
        let inputs = System18VideoInputs {
            tile_rom: &self.tile_rom,
            sprite_rom: &self.sprite_rom,
            tile_ram: bus.tile_ram(),
            text_ram: partial.map_or(bus.text_ram(), |p| &p.text_ram),
            sprite_ram: bus.sprite_ram(),
            palette_ram: bus.palette_ram(),
            display_enable: partial.map_or(bus.display_enable(), |p| p.display_enable),
            flip: partial.map_or(bus.flip(), |p| p.flip),
            mixing: partial.map_or(bus.vdp_mixing(), |p| p.vdp_mixing),
            tile_banks: partial.map_or(bus.tile_banks(), |p| p.tile_banks),
            sprite_banks: bus.sprite_banks(),
        };
        self.video
            .render_rows(&inputs, &mut self.framebuffer, start..end);
        self.rendered_rows = end;
    }
    /// Last rendered 320x224 RGBA frame.
    pub fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }

    /// SHA-256 (hex) of [`Self::framebuffer`].
    pub fn frame_hash(&self) -> String {
        Sha256::digest(&self.framebuffer)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// Evidence tap on the sound board; see [`System18SoundBoard::set_chip_tap`].
    pub fn set_chip_tap(&mut self, enabled: bool) {
        self.bus.sound_mut().set_chip_tap(enabled);
    }

    /// Evidence tap: main-CPU writes outside work RAM, stamped with the raster
    /// line and the instruction's start cycle within it.
    pub fn set_write_log(&mut self, enabled: bool) {
        self.bus.set_write_log(enabled);
        self.write_log = enabled.then(Vec::new);
    }

    /// (line, cycle in line, address, data, mask) since the last take, if logging.
    pub fn take_write_log(&mut self) -> Option<Vec<WriteLogEntry>> {
        self.write_log.as_mut().map(std::mem::take)
    }

    /// Evidence tap: per-step main CPU trace (see `cpu_trace`).
    pub fn set_cpu_trace(&mut self, enabled: bool) {
        self.cpu_trace = enabled.then(Vec::new);
    }

    pub fn take_cpu_trace(&mut self) -> Option<Vec<(u64, u32, u16)>> {
        self.cpu_trace.as_mut().map(std::mem::take)
    }

    /// Evidence tap on the Z80: see [`System18SoundBoard::set_port_log`].
    pub fn set_port_log(&mut self, enabled: bool) {
        self.bus.sound_mut().set_port_log(enabled);
    }

    pub fn take_port_log(&mut self) -> Option<Vec<(u64, u8, u8)>> {
        self.bus.sound_mut().take_port_log()
    }

    /// Per-chip levels (YM, PCM) since the last take, if tapping.
    pub fn take_chip_tap(&mut self) -> Option<(Vec<f32>, Vec<f32>)> {
        self.bus.sound_mut().take_chip_tap()
    }

    /// Mono samples at 44.1 kHz produced by the last frame.
    pub fn audio(&self) -> &[f32] {
        &self.audio
    }

    fn pending_level(&self) -> Option<u8> {
        let held = self.bus.irq_level();
        let vblank = if self.vblank_pending {
            VBLANK_IRQ_LEVEL
        } else {
            0
        };
        let level = held.max(vblank);
        (level > 0).then_some(level)
    }

    /// One instruction (or STOP idle up to `idle_limit`); returns cycles.
    fn step_main(&mut self, idle_limit: u64) -> u64 {
        let mut cycles = 0;
        if let Some(level) = self.pending_level() {
            match self.cpu.wake_stop_with_irq(&mut self.bus, level) {
                Ok(true) => {
                    if level == VBLANK_IRQ_LEVEL && self.vblank_pending {
                        self.vblank_pending = false;
                        self.vblank_irqs_taken += 1;
                    }
                    self.bus.acknowledge_irq(level);
                    if let Some(trace) = self.cpu_trace.as_mut() {
                        trace.push((self.trace_base, u32::MAX, u16::from(level)));
                    }
                    cycles += self.irq_entry.entry_cycles(self.trace_base + cycles);
                }
                Ok(false) => {}
                Err(detail) => {
                    self.main_fault = Some(format!("irq at {:06x}: {detail}", self.cpu.pc));
                    return idle_limit;
                }
            }
        }
        if self.bus.halt_requested() {
            // MC68000 STOP: the clock runs until an accepted interrupt.
            return cycles.max(idle_limit);
        }
        let pc = self.cpu.pc;
        let opcode = self.bus.read16(pc).unwrap_or(0xffff);
        self.bus.set_open_bus(opcode);
        if let Some(trace) = self.cpu_trace.as_mut() {
            trace.push((self.trace_base + cycles, pc, opcode));
        }
        match self.cpu.step(&mut self.bus) {
            Ok(spent) => cycles += u64::from(spent).max(1),
            Err(detail) => {
                self.main_fault = Some(format!("pc {pc:06x}: {detail}"));
                return idle_limit;
            }
        }
        if self.bus.take_sound_command().is_some() {
            self.sound_commands += 1;
        }
        cycles
    }

    pub fn summary(&self) -> System18Summary {
        let mut hasher = Sha256::new();
        for part in [
            self.bus.work_ram(),
            self.bus.tile_ram(),
            self.bus.text_ram(),
            self.bus.sprite_ram(),
            self.bus.palette_ram(),
            self.bus.sound().bus().ram(),
        ] {
            hasher.update(part);
        }
        let digest = hasher.finalize();
        System18Summary {
            frames: self.frame,
            main_pc: self.cpu.pc,
            sound_pc: self.bus.sound().program_counter(),
            main_cycles: self.main_cycles,
            sound_t_states: self.bus.sound().t_states(),
            vblank_irqs_taken: self.vblank_irqs_taken,
            sound_commands: self.sound_commands,
            palette_nonzero: self.bus.palette_ram().iter().filter(|&&b| b != 0).count(),
            main_fault: self.main_fault.clone(),
            sound_fault: self.bus.sound().fault().map(str::to_owned),
            vdp_enabled_frames: self.vdp_enabled_frames,
            grayscale_frames: self.grayscale_frames,
            state_digest: digest.iter().map(|b| format!("{b:02x}")).collect(),
        }
    }

    pub fn save_state(&self) -> Result<Vec<u8>, String> {
        let core = Core {
            media_digest: self.media_digest,
            coins: self.coins.clone(),
            cpu: self.cpu.clone(),
            bus_state: self.bus.save_state()?,
            frame: self.frame,
            main_cycles: self.main_cycles,
            main_frame_phase: self.main_frame_phase,
            sound_frame_phase: self.sound_frame_phase,
            vblank_pending: self.vblank_pending,
            vblank_irqs_taken: self.vblank_irqs_taken,
            sound_commands: self.sound_commands,
            main_fault: self.main_fault.clone(),
            video: self.video.clone(),
            audio_phase: self.audio_phase,
            vdp_enabled_frames: self.vdp_enabled_frames,
            grayscale_frames: self.grayscale_frames,
        };
        FORMAT
            .encode_serde::<MAX_MACHINE_STATE_BYTES, _>(&core)
            .map_err(|error| format!("System18 machine state encode failed: {error}"))
    }

    pub fn load_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        let core: Core = FORMAT
            .decode_serde::<MAX_MACHINE_STATE_BYTES, _>(bytes)
            .map_err(|error| format!("System18 machine state decode failed: {error}"))?;
        if core.media_digest != self.media_digest {
            return Err("System 18 save state belongs to different media".to_owned());
        }
        core.coins.validate_state()?;
        if core.frame > u64::MAX / 200_000
            || core
                .main_cycles
                .abs_diff(Self::granted(core.frame, MAIN_CLOCKS_X100))
                > 4096
            || core.vdp_enabled_frames > core.frame
            || core.grayscale_frames > core.frame
            || core.vblank_irqs_taken > core.frame
        {
            return Err("Invalid System 18 clock state".to_owned());
        }
        let mut bus = self.bus.clone();
        bus.load_state(&core.bus_state)?;
        bus.set_defer_sound_commands(true);
        self.bus = bus;
        self.coins = core.coins;
        self.cpu = core.cpu;
        self.frame = core.frame;
        self.main_cycles = core.main_cycles;
        self.main_frame_phase = core.main_frame_phase % REFRESH_X100;
        self.sound_frame_phase = core.sound_frame_phase % REFRESH_X100;
        self.vblank_pending = core.vblank_pending;
        self.vblank_irqs_taken = core.vblank_irqs_taken;
        self.sound_commands = core.sound_commands;
        self.main_fault = core.main_fault;
        self.video = core.video;
        self.audio_phase = core.audio_phase % REFRESH_X100;
        self.vdp_enabled_frames = core.vdp_enabled_frames;
        self.grayscale_frames = core.grayscale_frames;
        Ok(())
    }
}

#[cfg(test)]
#[path = "system18_machine_tests.rs"]
mod tests;
