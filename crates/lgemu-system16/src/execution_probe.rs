//! Bounded System 16 main-CPU execution probe publishing MAME-accurate
//! 320x224 RGBA frames ([`crate::video`]).

use crate::bus::{SoundEvent, System16MainCpuBus};
use crate::error::System16Error;
use crate::frame_clock::{System16FrameBudget, System16FrameClock};
use crate::input::{CoinMechanisms, System16FrameInput};
use crate::media::{System16BoardFamily, System16DipSwitches, System16ProductMedia};
use crate::sound::System16SoundBoard;
use crate::video::{SCREEN_HEIGHT, SCREEN_WIDTH, System16Video};
use lgemu_m68k::Cpu68000Lite;
use lgemu_m68k::M68kBus;
use lgemu_m68k::M68kIrqEntryTiming;

pub const SYSTEM16_PRODUCT_FRAME_WIDTH: usize = SCREEN_WIDTH;
pub const SYSTEM16_PRODUCT_FRAME_HEIGHT: usize = SCREEN_HEIGHT;
pub const SYSTEM16_PRODUCT_FRAME_RGBA_BYTES: usize =
    SYSTEM16_PRODUCT_FRAME_WIDTH * SYSTEM16_PRODUCT_FRAME_HEIGHT * 4;
/// Main 68000 clock in MAME `segas16a`/`segas16b`: 10 MHz (20 MHz XTAL / 2).
const SYSTEM16_MAIN_CPU_CLOCK_HZ: u64 = 10_000_000;
/// Nominal whole main-CPU clocks in one 60 Hz System 16A frame. Frames
/// actually run per-family rational budgets ([`crate::frame_clock`]): 16A
/// alternates between this and one more cycle, 16B (62_937 / 1_048 Hz) gets
/// about 166_515.
pub const SYSTEM16_PRODUCT_FRAME_MAIN_CYCLE_BUDGET: u64 = SYSTEM16_MAIN_CPU_CLOCK_HZ / 60;
/// 68000 autovectored interrupt acknowledge + exception processing.
/// Screen timing shared by both families: 262 lines per frame, lines 0-223
/// visible (MAME 16A `set_size(342, 262)` / `set_visarea(.., 0, 28*8-1)`;
/// 16B `set_raw(MASTER_CLOCK_25MHz/4, 400, 0, 320, 262, 0, 224)`).
const SCREEN_TOTAL_LINES: u64 = 262;
const SCREEN_VBLANK_START_LINE: u64 = 224;
/// 16B tilemap registers latch on scanline 261 (MAME `tilemap_16b_reset`).
const SCROLL_LATCH_LINE: u64 = 261;
/// `set_vblank_int("screen", irq4_line_hold)` in MAME `system16a` and
/// `system16b` (the i8751 configurations replace it; they are not supported).
const VBLANK_IRQ_LEVEL: u8 = 4;
/// 68000 cycles a held or spinning main CPU idles before the MCU catches up.
const MCU_IDLE_SLICE_CYCLES: u64 = 64;
/// Instruction cap per frame, a guard for instructions that report no cycles.
const MAIN_CPU_FRAME_STEP_CAP: u32 = 64_000;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct System16ExecutionProbe {
    main_cpu: Cpu68000Lite,
    bus: System16MainCpuBus,
    sound_board: System16SoundBoard,
    coins: CoinMechanisms,
    main_cpu_reset_applied: bool,
    frame: u64,
    total_main_cycles: u64,
    /// Per-family rational frame clock and the budgets of the current frame.
    frame_clock: System16FrameClock,
    frame_budget: System16FrameBudget,
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::vec::<_, u8, SYSTEM16_PRODUCT_FRAME_RGBA_BYTES>"
    )]
    framebuffer_rgba: Vec<u8>,
    video: System16Video,
    layout_id: String,
    media_digest: [u8; 32],
    /// Most recent main-CPU fault since the last reset.
    last_main_cpu_fault: Option<System16MainCpuFault>,
    /// Autovector entry timing (E-clock unless `LGEMU_AB_OFF=m68k-eclock`).
    /// Host configuration, read at construction; not part of the save format.
    #[serde(skip)]
    irq_entry: M68kIrqEntryTiming,
}

/// A main-CPU instruction the 68000 core could not complete.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct System16MainCpuFault {
    /// Address of the instruction (or interrupt entry) that failed.
    pub program_counter: u32,
    /// Word at `program_counter` on the main-CPU bus, when readable.
    pub opcode: Option<u16>,
    /// The 68000 core's error text.
    pub detail: String,
}

/// Why the main CPU stopped running in a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum System16MainCpuStop {
    /// The frame's main-CPU cycle budget was spent.
    BudgetReached,
    /// The per-frame instruction cap was hit before the cycle budget.
    StepCap,
    /// 315-5195 register 2 holds the 68000 RESET line.
    ResetHeld,
    /// The 68000 core failed; the product bridge still advances the frame.
    Fault(System16MainCpuFault),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct System16ExecutionFrameSummary {
    pub frame: u64,
    pub main_cycles: u64,
    pub total_main_cycles: u64,
    pub program_counter: u32,
    /// Z80 T-states executed this frame.
    pub sound_cycles: u64,
    pub sound_program_counter: u16,
    /// Main-CPU sound commands the Z80 read from the latch this frame.
    pub sound_latch_writes_consumed: u32,
    /// YM2151 data-port writes by the Z80 this frame.
    pub ym2151_register_writes: u32,
    /// Why main-CPU execution ended this frame.
    pub main_cpu_stop: System16MainCpuStop,
}

impl System16ExecutionProbe {
    /// System 18 media has a separate [`crate::System18Machine`] runtime.
    pub fn try_new(media: System16ProductMedia) -> Result<Self, System16Error> {
        if media.family == System16BoardFamily::System18 {
            return Err(System16Error::RuntimeNotImplemented {
                layout_id: media.layout_id,
                board: "Sega System 18",
            });
        }
        Ok(Self::new_runnable(media))
    }

    /// Builds a System 16A/16B board.
    ///
    /// # Panics
    /// On System 18 media; use [`Self::try_new`] for untrusted media.
    pub fn new(media: System16ProductMedia) -> Self {
        match Self::try_new(media) {
            Ok(probe) => probe,
            Err(error) => panic!("{error}"),
        }
    }

    fn new_runnable(media: System16ProductMedia) -> Self {
        let layout_id = media.layout_id.clone();
        let media_digest = state::media_digest(&media);
        Self {
            main_cpu: Cpu68000Lite::new(0),
            bus: System16MainCpuBus::from_media(&media),
            sound_board: System16SoundBoard::new(&media),
            coins: CoinMechanisms::default(),
            main_cpu_reset_applied: false,
            frame: 0,
            total_main_cycles: 0,
            frame_clock: System16FrameClock::new(media.family),
            frame_budget: System16FrameBudget::default(),
            framebuffer_rgba: vec![0; SYSTEM16_PRODUCT_FRAME_RGBA_BYTES],
            video: System16Video::new(),
            layout_id,
            media_digest,
            last_main_cpu_fault: None,
            irq_entry: M68kIrqEntryTiming::from_env(),
        }
    }

    pub fn layout_id(&self) -> &str {
        self.layout_id.as_str()
    }

    pub fn main_cpu(&self) -> &Cpu68000Lite {
        &self.main_cpu
    }

    /// Main-CPU bus, for diagnostics that inspect RAM and board state.
    pub fn main_bus(&self) -> &System16MainCpuBus {
        &self.bus
    }

    /// Current cabinet DIP switch banks (DSW1 / DSW2).
    pub const fn dip_switches(&self) -> System16DipSwitches {
        self.bus.dip_switches()
    }

    /// Replaces the cabinet DIP switch banks observed on the 68000 I/O ports.
    pub fn set_dip_switches(&mut self, switches: System16DipSwitches) {
        self.bus.set_dip_switches(switches);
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

    /// Most recent main-CPU fault since the last reset.
    pub fn last_main_cpu_fault(&self) -> Option<&System16MainCpuFault> {
        self.last_main_cpu_fault.as_ref()
    }

    pub fn sound_board(&self) -> &System16SoundBoard {
        &self.sound_board
    }

    /// Mono 44.1 kHz samples rendered by the last `run_frame`.
    pub fn audio_samples(&self) -> &[f32] {
        self.sound_board.audio_samples()
    }

    /// Machine reset: board devices (the 16B 315-5195 mapper returns to its
    /// boot map, the 16A PPI to mode 0x9b with its outputs driven to the sound
    /// board) and then the 68000 reset vectors.
    pub fn apply_main_cpu_reset(&mut self) -> Result<(), System16Error> {
        self.bus.reset_board();
        self.deliver_sound_events();
        self.main_cpu
            .apply_reset_vectors(&mut self.bus)
            .map_err(|reason| System16Error::MainCpuReset { reason })?;
        self.main_cpu_reset_applied = true;
        self.last_main_cpu_fault = None;
        Ok(())
    }

    /// Runs one main-CPU instruction, first accepting an interrupt the 16B
    /// mapper holds (register 4, MAME `HOLD_LINE`). Returns the cycles spent.
    pub fn step_main_cpu(&mut self) -> Result<u8, System16Error> {
        if !self.main_cpu_reset_applied {
            return Err(System16Error::MainCpuResetRequired);
        }
        self.execute_main_instruction(self.total_main_cycles)
            .map_err(|fault| System16Error::MainCpuStep {
                reason: fault.detail,
            })
    }

    /// `now` is the absolute main-CPU cycle, which sets the E-clock phase of
    /// an interrupt accepted before this instruction.
    fn execute_main_instruction(&mut self, now: u64) -> Result<u8, System16MainCpuFault> {
        let mut cycles = 0_u8;
        if let Some(level) = self.bus.pending_main_irq() {
            let program_counter = self.main_cpu.pc;
            let taken = self
                .main_cpu
                .wake_stop_with_irq(&mut self.bus, level)
                .map_err(|detail| self.main_cpu_fault(program_counter, detail))?;
            if taken {
                self.bus.acknowledge_main_irq(level);
                let entry = self.irq_entry.entry_cycles(now);
                cycles = u8::try_from(entry).unwrap_or(u8::MAX);
            }
        }
        let program_counter = self.main_cpu.pc;
        self.bus.set_open_bus_pc(program_counter);
        let stepped = self
            .main_cpu
            .step(&mut self.bus)
            .map_err(|detail| self.main_cpu_fault(program_counter, detail))?;
        Ok(cycles.saturating_add(stepped))
    }

    fn main_cpu_fault(&self, program_counter: u32, detail: String) -> System16MainCpuFault {
        System16MainCpuFault {
            program_counter,
            opcode: self.bus.read16(program_counter).ok(),
            detail,
        }
    }

    /// Advances one frame with `input` latched at its start.
    ///
    /// The main CPU and the Z80 run interleaved: the Z80 catches up at the end
    /// of every scanline, and before any sound command takes effect (MAME
    /// `synchronize` on 16A PPI writes and 16B mapper sound writes), so a
    /// command reaches the Z80 at the time the 68000 wrote it. The 320x224
    /// RGBA frame is composed when VBLANK starts (line 224, where MAME's
    /// `screen_update` sees the finished frame), before the VBLANK interrupt
    /// lets the game touch video RAM; the 16B scroll registers latch at line
    /// 261.
    pub fn run_frame(
        &mut self,
        input: System16FrameInput,
    ) -> Result<System16ExecutionFrameSummary, System16Error> {
        if !self.main_cpu_reset_applied {
            return Err(System16Error::MainCpuResetRequired);
        }
        let ports = self.coins.frame_ports(&input);
        self.bus.set_input_ports(ports);
        self.sound_board.begin_frame();
        self.frame_budget = self.frame_clock.next_frame();

        let mut main_cycles = 0_u64;
        let mut main_steps = 0_u32;
        let mut stop = None;
        let mut mcu_cycles = 0_u64;
        for line in 0..SCREEN_TOTAL_LINES {
            if line == 0 {
                self.bus.set_mcu_vblank(false);
            }
            if line == SCREEN_VBLANK_START_LINE {
                self.video
                    .render(&self.bus.video_memory(), &mut self.framebuffer_rgba);
                // A real 8751 replaces the screen IRQ4 (`remove_vblank_int` /
                // `i8751_main_cpu_vblank`) and sees VBLANK on INT0.
                if self.bus.has_mcu() {
                    self.bus.set_mcu_vblank(true);
                } else {
                    self.bus.hold_main_irq(VBLANK_IRQ_LEVEL);
                    self.bus.run_mcu_vblank_sim();
                }
            }
            if line == SCROLL_LATCH_LINE {
                self.video.latch_scroll_registers(self.bus.text_ram());
            }
            let line_end = self.frame_budget.main_cycles * (line + 1) / SCREEN_TOTAL_LINES;
            while stop.is_none() && main_cycles < line_end {
                // MC68000 STOP: no instruction runs until an interrupt above
                // the SR mask (or level 7) arrives; the clock keeps running.
                if self.main_cpu_waiting_in_stop() {
                    let mut idle = line_end - main_cycles;
                    if self.bus.has_mcu() {
                        idle = idle.min(MCU_IDLE_SLICE_CYCLES);
                    }
                    main_cycles += idle;
                    if self.bus.sound_sync_pending() {
                        self.synchronize_sound(main_cycles);
                    }
                    if self.bus.has_mcu() {
                        stop = self.advance_mcu(main_cycles, &mut mcu_cycles);
                    }
                    continue;
                }
                if self.bus.has_mcu() {
                    // The MCU holds the 68000 in reset, or `spin_68k_w` idles it;
                    // idle in short slices so the MCU can release it mid-line.
                    let idle = if self.bus.main_cpu_reset_asserted() {
                        (line_end - main_cycles).min(MCU_IDLE_SLICE_CYCLES)
                    } else {
                        self.bus
                            .consume_main_spin((line_end - main_cycles).min(MCU_IDLE_SLICE_CYCLES))
                    };
                    if idle > 0 {
                        main_cycles += idle;
                        stop = self.advance_mcu(main_cycles, &mut mcu_cycles);
                        continue;
                    }
                }
                stop = self.step_main_in_frame(&mut main_cycles, &mut main_steps);
                if self.bus.sound_sync_pending() {
                    self.synchronize_sound(main_cycles);
                }
                if stop.is_none() && self.bus.has_mcu() {
                    stop = self.advance_mcu(main_cycles, &mut mcu_cycles);
                }
            }
            // A main CPU that stopped (reset held, fault, step cap) leaves the
            // video clock and the sound CPU running to the end of the frame.
            self.synchronize_sound(line_end.max(main_cycles));
            if self.bus.has_mcu() {
                let mcu_stop = self.advance_mcu(line_end.max(main_cycles), &mut mcu_cycles);
                stop = stop.or(mcu_stop);
            }
        }
        let main_cpu_stop = stop.unwrap_or(System16MainCpuStop::BudgetReached);
        self.total_main_cycles = self.total_main_cycles.saturating_add(main_cycles);
        let sound = self.sound_board.finish_frame();
        self.frame = self.frame.saturating_add(1);
        Ok(System16ExecutionFrameSummary {
            frame: self.frame,
            main_cycles,
            total_main_cycles: self.total_main_cycles,
            program_counter: self.main_cpu.pc,
            sound_cycles: sound.cycles,
            sound_program_counter: self.sound_board.program_counter(),
            sound_latch_writes_consumed: sound.latch_writes_consumed,
            ym2151_register_writes: sound.ym2151_register_writes,
            main_cpu_stop,
        })
    }

    /// The 68000 sits in STOP with no interrupt it would accept.
    fn main_cpu_waiting_in_stop(&self) -> bool {
        if !self.bus.main_cpu_stopped() {
            return false;
        }
        let mask = ((self.main_cpu.sr >> 8) & 7) as u8;
        !self
            .bus
            .pending_main_irq()
            .is_some_and(|level| level == 7 || level > mask)
    }

    /// Runs one main-CPU instruction inside a frame; `Some` when the main CPU
    /// cannot continue this frame.
    fn step_main_in_frame(
        &mut self,
        main_cycles: &mut u64,
        main_steps: &mut u32,
    ) -> Option<System16MainCpuStop> {
        if *main_steps >= MAIN_CPU_FRAME_STEP_CAP {
            return Some(System16MainCpuStop::StepCap);
        }
        // 315-5195 register 2 = 3 holds the 68000 RESET line (MAME
        // `INPUT_LINE_RESET`); nothing on this board releases it.
        if self.bus.main_cpu_reset_asserted() {
            return Some(System16MainCpuStop::ResetHeld);
        }
        let now = self.total_main_cycles.saturating_add(*main_cycles);
        let result = self.execute_main_instruction(now);
        match result {
            Ok(stepped) => {
                *main_cycles = main_cycles.saturating_add(u64::from(stepped.max(1)));
                *main_steps = main_steps.saturating_add(1);
                None
            }
            Err(fault) => {
                // Keep the product bridge fail-open for guest faults: the
                // frame still advances and publishes a media-bound framebuffer
                // so a headless run can observe progress before the fault is reported.
                self.last_main_cpu_fault = Some(fault.clone());
                Some(System16MainCpuStop::Fault(fault))
            }
        }
    }

    /// Runs the 8751 up to main-CPU time `main_cycles` (instruction-level
    /// interleave: its 68000 IRQ pulses last only a few dozen MCU cycles,
    /// which MAME catches with `perfect_quantum`). Applies the 68000 reset
    /// release it causes.
    fn advance_mcu(
        &mut self,
        main_cycles: u64,
        mcu_cycles: &mut u64,
    ) -> Option<System16MainCpuStop> {
        let main_budget = self.frame_budget.main_cycles.max(1);
        let target = self.frame_budget.mcu_cycles * main_cycles.min(main_budget) / main_budget;
        if target <= *mcu_cycles {
            return None;
        }
        self.bus.run_mcu((target - *mcu_cycles) as i64);
        *mcu_cycles = target;
        if self.bus.sound_sync_pending() {
            self.synchronize_sound(main_cycles);
        }
        if self.bus.take_main_cpu_reset_release() {
            // INPUT_LINE_RESET released: the 68000 restarts from its vectors.
            if let Err(detail) = self.main_cpu.apply_reset_vectors(&mut self.bus) {
                let fault = self.main_cpu_fault(self.main_cpu.pc, detail);
                self.last_main_cpu_fault = Some(fault.clone());
                return Some(System16MainCpuStop::Fault(fault));
            }
        }
        None
    }

    /// Brings the Z80 to main-CPU time `main_cycles`, hands its latch
    /// acknowledge to the 16A PPI, then applies the main CPU's deferred sound
    /// writes in order.
    fn synchronize_sound(&mut self, main_cycles: u64) {
        self.sound_board
            .run_until(main_cycles, self.frame_budget.main_cycles);
        if self.sound_board.take_latch_acknowledge() {
            self.bus.acknowledge_sound_latch();
        }
        self.bus.apply_deferred_ppi_writes();
        self.deliver_sound_events();
    }

    fn deliver_sound_events(&mut self) {
        for event in self.bus.drain_sound_events() {
            match event {
                SoundEvent::LatchWrite(command) => self.sound_board.write_latch(command),
                SoundEvent::NmiLine(asserted) => self.sound_board.set_nmi_line(asserted),
            }
        }
    }
}

#[cfg(test)]
#[path = "execution_probe_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "dip_switch_tests.rs"]
mod dip_switch_tests;

#[path = "execution_state.rs"]
mod state;
pub use state::SYSTEM16_MAX_SAVE_STATE_BYTES;
pub(crate) use state::media_digest;
