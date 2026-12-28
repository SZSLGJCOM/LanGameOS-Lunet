pub(crate) mod state;

use lgemu_sh2::{
    Sh2BlockCache, Sh2BlockCacheStats, Sh2Bus, Sh2Cpu, Sh2DataAlignmentPolicy, Sh2Endianness,
    Sh2Error,
};

use crate::ppu_timer_clock::{Cps3PpuTimerClock, Cps3ReferenceBoardClock};
use crate::sh7604::Cps3Sh7604InterruptResolution;
use crate::{
    CPS3_BOOT_FLASH_BASE_ADDRESS, Cps3CabinetInput, Cps3EepromStorage, Cps3IoState,
    Cps3IrqAckState, Cps3IrqState, Cps3PpuRenderView, Cps3PpuState, Cps3ReferenceVideoTimingState,
    Cps3ScoreScreenRenderView, Cps3ScoreScreenState, Cps3ScsiTraceState, Cps3Sh7604BscState,
    Cps3Sh7604CcrState, Cps3Sh7604DmacState, Cps3Sh7604FmrSbycrState, Cps3Sh7604IntcState,
    Cps3Sh7604WtcntState, Cps3SoundState,
    error::{Cps3BusError, Cps3MainCpuError, Cps3MemoryMapError},
    memory::{Cps3MappedBus, Cps3ProgramImage, Cps3WritableRam},
    program_views::{
        Cps3BootRomWriteState, Cps3ClockedIntervalTotals, Cps3MainCpuBus, Cps3MainCpuBusError,
        Cps3ProgramViews, Cps3UnmappedBusAccess, Cps3UnselectedIoBusState,
        Cps3UnselectedPpuBusState,
    },
};

const CPS3_STACK_POINTER_REGISTER: usize = 15;
const CPS3_RESET_STACK_VECTOR_ADDRESS: u32 = CPS3_BOOT_FLASH_BASE_ADDRESS + 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cps3BootVectors {
    entry_point: u32,
    stack_pointer: u32,
}

/// Summary of one host-scheduled CPU execution interval.
///
/// An interval is intentionally not a video frame: it carries no display timing or pixels. It may
/// retire fewer instructions than requested when the CPU enters SH-2 SLEEP and no eligible
/// board-resolved interrupt wakes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps3ExecutionInterval {
    pub start_pc: u32,
    pub end_pc: u32,
    pub instructions_retired: u32,
    pub delay_slots_retired: u32,
    /// Accepted external-IRL entries; these do not count against `instructions_retired`.
    pub interrupts_accepted: u32,
    /// Whether the SH-2 remains in SLEEP when this interval returns.
    pub waiting_for_interrupt: bool,
}

/// Caller-owned inputs for one explicitly timed CPS-3 research slice.
///
/// The PPU and reference-video values deliberately do not derive from SH-2
/// instruction retirement or minimum core cycles. They are independent host
/// scheduler inputs, so this type cannot claim a physical CPU-to-device clock
/// relationship.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps3ResearchTimeSlice {
    /// Maximum number of SH-2 instructions to retire after the device inputs
    /// at this slice boundary have been applied.
    pub instruction_budget: u32,
    /// Caller-supplied PPU board-time increment in the existing bounded
    /// research microsecond unit.
    pub ppu_elapsed_microseconds: u32,
    /// Caller-supplied increment in the initial reference-video profile.
    pub reference_video_ticks: u64,
}

/// Result of one explicitly timed CPS-3 research slice.
///
/// Device-time availability describes the board mapping, not a completeness
/// or timing-accuracy assertion. A direct synthetic CPU fixture has neither
/// device clock; a split CPS-3 board has both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps3ResearchTimeSliceResult {
    /// CPU work performed after the caller-supplied device boundary.
    pub execution: Cps3ExecutionInterval,
    /// Whether this board owns the bounded PPU timing state.
    pub ppu_timing_available: bool,
    /// Whether this board owns the reference-video timing state.
    pub reference_video_timing_available: bool,
    /// Whether this slice crossed the reference profile's VBlank boundary.
    pub vblank_risen: bool,
}

/// Summary of an interval whose PPU timers advanced from documented minimum SH-2 core cycles.
///
/// Reference-video/VBlank timing remains caller-owned. This is not a complete board clock or a
/// frame runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps3PpuTimerClockedExecutionInterval {
    pub execution: Cps3ExecutionInterval,
    /// Documented minimum SH-2 core cycles consumed by the interval's retired instructions and
    /// accepted interrupts. This excludes bus waits and is not an elapsed board-time measurement.
    pub minimum_core_cycles_elapsed: u32,
    /// Whole microseconds supplied to the existing bounded PPU timers after CPU work.
    pub ppu_elapsed_microseconds: u32,
    /// Whether this board owns a PPU timing state that received those elapsed microseconds.
    pub ppu_timing_available: bool,
}

/// Summary of an interval whose PPU timers and initial reference-video profile advanced from
/// documented minimum SH-2 core cycles.
///
/// This remains a bounded reference clock: it excludes bus waits, rendering, audio, input, and a
/// complete CPS-3 event scheduler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps3ReferenceClockedExecutionInterval {
    pub execution: Cps3ExecutionInterval,
    /// Documented minimum SH-2 core cycles consumed by the interval's retired instructions and
    /// accepted interrupts. This excludes bus waits and is not an elapsed board-time measurement.
    pub minimum_core_cycles_elapsed: u32,
    /// Whole microseconds supplied to the existing bounded PPU timers after CPU work.
    pub ppu_elapsed_microseconds: u32,
    /// Whole ticks supplied to the initial bounded reference-video profile after CPU work.
    pub reference_video_ticks: u64,
    /// Whether this board owns a PPU timing state that received elapsed microseconds.
    pub ppu_timing_available: bool,
    /// Whether this board owns a reference-video timing state that received elapsed ticks.
    pub reference_video_timing_available: bool,
    /// Whether any post-CPU timing boundary crossed the initial profile's VBlank rising edge.
    pub vblank_risen: bool,
}

/// A small research board that owns a single SH-2 CPU and two explicit memory mappings.
#[derive(Clone)]
pub struct Cps3MainCpuBoard {
    cpu: Sh2Cpu,
    bus: Cps3BoardBus,
    has_been_reset: bool,
    /// Host-only SH-2 decoded-instruction cache; never saved, cleared on restore and clone.
    block_cache: Sh2BlockCache,
}

impl Cps3MainCpuBoard {
    pub fn new(
        program: Cps3ProgramImage,
        ram: Cps3WritableRam,
        endianness: Sh2Endianness,
    ) -> Result<Self, Cps3MemoryMapError> {
        Ok(Self {
            cpu: Sh2Cpu::new_with_data_alignment_policy(
                endianness,
                Sh2DataAlignmentPolicy::BytewiseFallback,
            ),
            bus: Cps3BoardBus::Unified(Cps3MappedBus::new(program, ram)?),
            has_been_reset: false,
            block_cache: Sh2BlockCache::default(),
        })
    }

    /// Creates a research CPU board with distinct raw-data and opcode mappings.
    ///
    /// The supplied [`Cps3ProgramViews`] does not discover media. It keeps raw installed bytes
    /// inspectable while the board reads operands and instructions from the explicitly prepared
    /// CPU program view for each mapped program device. CPS-3's reviewed custom SH-2 derivative
    /// compatibility path explicitly permits unaligned data transactions; instruction fetches
    /// remain strictly aligned in the shared CPU core.
    pub fn from_program_views(
        program_views: Cps3ProgramViews,
        ram: Cps3WritableRam,
        endianness: Sh2Endianness,
    ) -> Result<Self, Cps3MainCpuBusError> {
        Ok(Self {
            cpu: Sh2Cpu::new_with_data_alignment_policy(
                endianness,
                Sh2DataAlignmentPolicy::BytewiseFallback,
            ),
            bus: Cps3BoardBus::Split(Box::new(Cps3MainCpuBus::new(program_views, ram)?)),
            has_been_reset: false,
            block_cache: Sh2BlockCache::default(),
        })
    }

    /// Resets CPU state at a mapped, complete 16-bit program instruction.
    ///
    /// This is a CPU-only reset. It does not reset mapped CPS-3 device state, source latches, or
    /// reference-video phase.
    pub fn reset(&mut self, entry_point: u32) -> Result<(), Cps3MainCpuError> {
        if !self.bus.program_contains_instruction(entry_point) {
            return Err(Cps3MainCpuError::ResetEntryOutsideProgram { entry_point });
        }
        self.cpu
            .reset(entry_point)
            .map_err(Cps3MainCpuError::ResetProgramCounter)?;
        self.has_been_reset = true;
        Ok(())
    }

    /// Resets from the decrypted CPS-3 boot vectors in the prepared opcode view.
    ///
    /// This intentionally differs from [`Self::reset`]: it is only available on a board made
    /// from [`Cps3ProgramViews`] and reads the big-endian initial PC at `0x0000_0000` plus R15 at
    /// `0x0000_0004`. The entry must fetch a complete opcode and R15 must be able to pre-decrement
    /// push one aligned longword into the supplied RAM. Raw installed-media bytes are never used.
    /// Like [`Self::reset`], this does not reset mapped CPS-3 device state, source latches, or
    /// reference-video phase.
    pub fn reset_from_boot_vectors(&mut self) -> Result<(), Cps3MainCpuError> {
        let vectors = self.bus.boot_vectors()?;
        if !self.bus.program_contains_instruction(vectors.entry_point) {
            return Err(Cps3MainCpuError::ResetEntryOutsideProgram {
                entry_point: vectors.entry_point,
            });
        }
        if !self
            .bus
            .accepts_initial_stack_pointer(vectors.stack_pointer)
        {
            return Err(Cps3MainCpuError::ResetStackOutsideRam {
                stack_pointer: vectors.stack_pointer,
            });
        }

        self.cpu
            .reset(vectors.entry_point)
            .map_err(Cps3MainCpuError::ResetProgramCounter)?;
        self.cpu
            .set_register(CPS3_STACK_POINTER_REGISTER, vectors.stack_pointer)
            .map_err(Cps3MainCpuError::ResetStackPointer)?;
        self.has_been_reset = true;
        Ok(())
    }

    /// Retires up to a caller-provided instruction budget.
    ///
    /// The caller owns any real scheduler cadence. Before each retired instruction, an explicit
    /// CPS-3 board may accept one resolved external-IRL entry; acceptance does not consume this
    /// instruction budget and never clears its source latch. If the CPU remains in SLEEP after
    /// that check, retirement stops and the returned interval reports the actual count plus
    /// `waiting_for_interrupt`. This method does not synthesize video, audio, input, or a CPS-3
    /// timing profile.
    pub fn run_interval(
        &mut self,
        instruction_budget: u32,
    ) -> Result<Cps3ExecutionInterval, Cps3MainCpuError> {
        self.validate_interval_request(instruction_budget)?;
        self.run_interval_validated(instruction_budget, |_, _| {})
    }

    /// Applies one host-supplied research-device boundary, then runs the
    /// bounded SH-2 interval that follows it.
    ///
    /// PPU completion and a reference VBlank crossing can assert their source
    /// latches before SH7604 arbitration, allowing a sleeping CPU to accept an
    /// eligible IRQ in this same call. Device work caused by the subsequently
    /// retired instructions is intentionally not timed until a later slice.
    /// This is explicit host scheduling, not CPU-cycle-derived or
    /// cycle-accurate CPS-3 timing.
    pub fn run_research_time_slice(
        &mut self,
        slice: Cps3ResearchTimeSlice,
    ) -> Result<Cps3ResearchTimeSliceResult, Cps3MainCpuError> {
        self.validate_interval_request(slice.instruction_budget)?;

        let ppu_timing_available = self.bus.advance_ppu_time(slice.ppu_elapsed_microseconds);
        let vblank_risen = self
            .bus
            .advance_reference_video_ticks_with_edge(slice.reference_video_ticks);
        let reference_video_timing_available = vblank_risen.is_some();
        let execution = self.run_interval_validated(slice.instruction_budget, |_, _| {})?;

        Ok(Cps3ResearchTimeSliceResult {
            execution,
            ppu_timing_available,
            reference_video_timing_available,
            vblank_risen: vblank_risen.unwrap_or(false),
        })
    }

    /// Runs one bounded interval while advancing the PPU's existing timers from documented minimum
    /// SH-2 core cycles.
    ///
    /// This leaves reference-video/VBlank advancement caller-owned and deliberately excludes bus
    /// wait states, rendering, audio, input sampling, and a complete board scheduler. Keep the
    /// caller-owned [`Cps3PpuTimerClock`] across intervals to preserve fractional cycle time.
    pub fn run_ppu_timer_clocked_interval(
        &mut self,
        ppu_timer_clock: &mut Cps3PpuTimerClock,
        instruction_budget: u32,
    ) -> Result<Cps3PpuTimerClockedExecutionInterval, Cps3MainCpuError> {
        self.validate_interval_request(instruction_budget)?;
        let mut ppu_elapsed_microseconds: u32 = 0;
        let mut ppu_timing_available = false;
        let mut minimum_core_cycles_elapsed: u32 = 0;
        let execution = self.run_interval_validated(instruction_budget, |bus, core_cycles| {
            minimum_core_cycles_elapsed =
                minimum_core_cycles_elapsed.saturating_add(u32::from(core_cycles));
            let elapsed_microseconds = ppu_timer_clock.advance_minimum_core_cycles(core_cycles);
            ppu_elapsed_microseconds =
                ppu_elapsed_microseconds.saturating_add(elapsed_microseconds);
            if elapsed_microseconds > 0 {
                ppu_timing_available |= bus.advance_ppu_time(elapsed_microseconds);
            }
        })?;

        Ok(Cps3PpuTimerClockedExecutionInterval {
            execution,
            minimum_core_cycles_elapsed,
            ppu_elapsed_microseconds,
            ppu_timing_available,
        })
    }

    /// Runs one bounded interval while advancing PPU timers and the initial reference-video profile
    /// from documented minimum SH-2 core cycles.
    ///
    /// This is an opt-in startup/reference path, not a full CPS-3 scheduler: it excludes bus wait
    /// states, rendering, audio, input sampling, and physical frame pacing. Keep the caller-owned
    /// [`Cps3ReferenceBoardClock`] across intervals to preserve fractional PPU and video time.
    pub fn run_reference_clocked_interval(
        &mut self,
        reference_clock: &mut Cps3ReferenceBoardClock,
        instruction_budget: u32,
    ) -> Result<Cps3ReferenceClockedExecutionInterval, Cps3MainCpuError> {
        self.validate_interval_request(instruction_budget)?;
        // The zero-length PPU advance is the timing-availability probe of the per-instruction
        // path below; keep it so split boards apply it at the same point.
        let ppu_timing_available = self.bus.advance_ppu_time(0);
        if self.bus.begin_clocked_interval(*reference_clock) {
            // Split boards defer retired core cycles up to the next PPU DMA completion or VBlank
            // edge; see `Cps3MainCpuBus::defer_core_cycles` for why this is event-exact.
            let mut minimum_core_cycles_elapsed: u32 = 0;
            let execution = self.run_interval_validated(instruction_budget, |bus, core_cycles| {
                minimum_core_cycles_elapsed =
                    minimum_core_cycles_elapsed.saturating_add(u32::from(core_cycles));
                bus.defer_core_cycles(core_cycles);
            });
            // Apply the cycles still pending (always short of the next event), including on
            // error, so the board and clock leave the interval exactly as per-instruction
            // advancing would.
            if let Some(totals) = self.bus.finish_clocked_interval() {
                *reference_clock = totals.clock;
                return Ok(Cps3ReferenceClockedExecutionInterval {
                    execution: execution?,
                    minimum_core_cycles_elapsed,
                    ppu_elapsed_microseconds: totals.ppu_microseconds,
                    reference_video_ticks: totals.video_ticks,
                    ppu_timing_available,
                    reference_video_timing_available: true,
                    vblank_risen: totals.vblank_risen,
                });
            }
        }

        let mut minimum_core_cycles_elapsed: u32 = 0;
        let mut ppu_elapsed_microseconds: u32 = 0;
        let mut reference_video_ticks: u64 = 0;
        let mut ppu_timing_available = ppu_timing_available;
        let mut vblank_risen = false;
        let mut reference_video_timing_available = self
            .bus
            .advance_reference_video_ticks_with_edge(0)
            .is_some();
        let execution = self.run_interval_validated(instruction_budget, |bus, core_cycles| {
            minimum_core_cycles_elapsed =
                minimum_core_cycles_elapsed.saturating_add(u32::from(core_cycles));
            let advance = reference_clock.advance_minimum_core_cycles(core_cycles);
            ppu_elapsed_microseconds =
                ppu_elapsed_microseconds.saturating_add(advance.ppu_elapsed_microseconds);
            reference_video_ticks =
                reference_video_ticks.saturating_add(advance.reference_video_ticks);
            if advance.ppu_elapsed_microseconds > 0 {
                ppu_timing_available |= bus.advance_ppu_time(advance.ppu_elapsed_microseconds);
            }
            if advance.reference_video_ticks > 0
                && let Some(crossed_vblank) =
                    bus.advance_reference_video_ticks_with_edge(advance.reference_video_ticks)
            {
                reference_video_timing_available = true;
                vblank_risen |= crossed_vblank;
            }
        })?;

        Ok(Cps3ReferenceClockedExecutionInterval {
            execution,
            minimum_core_cycles_elapsed,
            ppu_elapsed_microseconds,
            reference_video_ticks,
            ppu_timing_available,
            reference_video_timing_available,
            vblank_risen,
        })
    }

    fn validate_interval_request(&self, instruction_budget: u32) -> Result<(), Cps3MainCpuError> {
        if !self.has_been_reset {
            return Err(Cps3MainCpuError::ResetRequired);
        }
        if instruction_budget == 0 {
            return Err(Cps3MainCpuError::EmptyIntervalInstructionBudget);
        }
        Ok(())
    }

    fn run_interval_validated<F>(
        &mut self,
        instruction_budget: u32,
        mut advance_core_cycles: F,
    ) -> Result<Cps3ExecutionInterval, Cps3MainCpuError>
    where
        F: FnMut(&mut Cps3BoardBus, u8),
    {
        if self.block_cache.is_enabled() {
            return self.run_interval_blocks(instruction_budget, advance_core_cycles);
        }
        let start_pc = self.cpu.pc();
        let mut instructions_retired: u32 = 0;
        let mut delay_slots_retired = 0;
        let mut interrupts_accepted: u32 = 0;
        for _ in 0..instruction_budget {
            match self.bus.resolve_pending_irl() {
                Cps3Sh7604InterruptResolution::None => {}
                Cps3Sh7604InterruptResolution::AutoVector(request) => {
                    if let Some(delivery) = self
                        .cpu
                        .service_maskable_interrupt(&mut self.bus, request)
                        .map_err(Cps3MainCpuError::Cpu)?
                    {
                        interrupts_accepted = interrupts_accepted.saturating_add(1);
                        let core_cycles = delivery.minimum_core_cycles();
                        advance_core_cycles(&mut self.bus, core_cycles);
                    }
                }
                Cps3Sh7604InterruptResolution::ExternalVectorRequired { priority } => {
                    if self.cpu.can_accept_maskable_interrupt(priority) {
                        return Err(Cps3MainCpuError::ExternalInterruptVectorRequired { priority });
                    }
                }
            }
            if self.cpu.is_sleeping() {
                break;
            }
            let instruction_pc = self.cpu.pc();
            self.bus.clear_last_unmapped_access();
            self.bus.set_research_instruction_pc(Some(instruction_pc));
            let step = match self
                .cpu
                .step_with_block_cache(&mut self.bus, &mut self.block_cache)
            {
                Ok(step) => step,
                Err(Sh2Error::Bus(Cps3BusError::ScsiTraceRequired { access })) => {
                    return Err(Cps3MainCpuError::ScsiTraceRequired {
                        pc: instruction_pc,
                        access,
                    });
                }
                Err(Sh2Error::Bus(error)) => {
                    return Err(Cps3MainCpuError::BusAccess {
                        pc: instruction_pc,
                        error,
                        unmapped_access: self.bus.last_unmapped_access(),
                    });
                }
                Err(error) => return Err(Cps3MainCpuError::Cpu(error)),
            };
            instructions_retired = instructions_retired.saturating_add(1);
            advance_core_cycles(&mut self.bus, step.core_cycles);
            delay_slots_retired += u32::from(step.was_delay_slot);
        }

        Ok(Cps3ExecutionInterval {
            start_pc,
            end_pc: self.cpu.pc(),
            instructions_retired,
            delay_slots_retired,
            interrupts_accepted,
            waiting_for_interrupt: self.cpu.is_sleeping(),
        })
    }

    /// Block-level form of [`Self::run_interval_validated`] used while the SH-2 block cache is on.
    ///
    /// The per-instruction interval loop resolves pending IRL requests and checks SLEEP before
    /// every instruction. Here that is done once per basic block: a block runs cached
    /// instructions back to back and ends after a branch's delay slot (block boundary), at
    /// SLEEP, at the end of the instruction budget, while an interrupt is pending at all (then
    /// every instruction is its own block, as the SR mask may change), or as soon as the bus's
    /// block-break generation moves. That generation advances on every device access (memory-
    /// mapped I/O reads and writes, IRQ acknowledges, INTC/CCR writes, DMA kicks, flash
    /// commands) and every IRQ source assertion (PPU DMA completion, VBlank), which are the only
    /// ways the IRL resolution can change. Skipped resolutions therefore would all have been
    /// `None`, so execution, cycle accounting (still applied per instruction through the same
    /// callback, deferring to the bus's event deadline), and errors are identical.
    #[inline(never)]
    fn run_interval_blocks<F>(
        &mut self,
        instruction_budget: u32,
        mut advance_core_cycles: F,
    ) -> Result<Cps3ExecutionInterval, Cps3MainCpuError>
    where
        F: FnMut(&mut Cps3BoardBus, u8),
    {
        let start_pc = self.cpu.pc();
        let mut instructions_retired: u32 = 0;
        let mut delay_slots_retired = 0;
        let mut interrupts_accepted: u32 = 0;
        'interval: while instructions_retired < instruction_budget {
            let irl_quiet = match self.bus.resolve_pending_irl() {
                Cps3Sh7604InterruptResolution::None => true,
                Cps3Sh7604InterruptResolution::AutoVector(request) => {
                    if let Some(delivery) = self
                        .cpu
                        .service_maskable_interrupt(&mut self.bus, request)
                        .map_err(Cps3MainCpuError::Cpu)?
                    {
                        interrupts_accepted = interrupts_accepted.saturating_add(1);
                        let core_cycles = delivery.minimum_core_cycles();
                        advance_core_cycles(&mut self.bus, core_cycles);
                    }
                    false
                }
                Cps3Sh7604InterruptResolution::ExternalVectorRequired { priority } => {
                    if self.cpu.can_accept_maskable_interrupt(priority) {
                        return Err(Cps3MainCpuError::ExternalInterruptVectorRequired { priority });
                    }
                    false
                }
            };
            if self.cpu.is_sleeping() {
                break;
            }
            let generation = self.bus.block_break_generation();
            // Every code-epoch mutation (flash write/command, CCR write, DMAC transfer) is a
            // device access and so moves `generation`, ending this block right after it: the
            // epoch is constant for the whole block and is read once here.
            let block_epoch = self.bus.code_cache_epoch();
            self.block_cache.note_block();
            loop {
                let instruction_pc = self.cpu.pc();
                self.bus.clear_last_unmapped_access();
                self.bus.set_research_instruction_pc(Some(instruction_pc));
                let step = match self.cpu.step_with_block_cache_in_block(
                    &mut self.bus,
                    &mut self.block_cache,
                    block_epoch,
                ) {
                    Ok(step) => step,
                    Err(Sh2Error::Bus(Cps3BusError::ScsiTraceRequired { access })) => {
                        return Err(Cps3MainCpuError::ScsiTraceRequired {
                            pc: instruction_pc,
                            access,
                        });
                    }
                    Err(Sh2Error::Bus(error)) => {
                        return Err(Cps3MainCpuError::BusAccess {
                            pc: instruction_pc,
                            error,
                            unmapped_access: self.bus.last_unmapped_access(),
                        });
                    }
                    Err(error) => return Err(Cps3MainCpuError::Cpu(error)),
                };
                instructions_retired = instructions_retired.saturating_add(1);
                advance_core_cycles(&mut self.bus, step.core_cycles);
                delay_slots_retired += u32::from(step.was_delay_slot);
                if instructions_retired >= instruction_budget {
                    break 'interval;
                }
                if !irl_quiet
                    || step.was_delay_slot
                    || self.cpu.is_sleeping()
                    || self.bus.block_break_generation() != generation
                {
                    break;
                }
            }
        }

        Ok(Cps3ExecutionInterval {
            start_pc,
            end_pc: self.cpu.pc(),
            instructions_retired,
            delay_slots_retired,
            interrupts_accepted,
            waiting_for_interrupt: self.cpu.is_sleeping(),
        })
    }

    pub const fn cpu(&self) -> &Sh2Cpu {
        &self.cpu
    }

    /// Research-only: repositions the SH-2 program counter (diagnostic probes).
    pub(crate) fn force_cpu_pc(
        &mut self,
        pc: u32,
    ) -> Result<(), lgemu_sh2::Sh2ProgramCounterError> {
        self.cpu.set_pc(pc)
    }

    /// Runtime A/B switch for the SH-2 block cache (enabled by default). Results are
    /// architecturally identical either way; only host speed differs.
    pub fn set_sh2_block_cache_enabled(&mut self, enabled: bool) {
        self.block_cache.set_enabled(enabled);
    }

    pub fn attach_scsi_without_drive(&mut self) -> bool {
        match &mut self.bus {
            Cps3BoardBus::Split(bus) => {
                bus.attach_scsi_without_drive();
                true
            }
            Cps3BoardBus::Unified(_) => false,
        }
    }

    pub fn dump_simm_lanes(&self) -> Vec<(u8, u8, Vec<u8>)> {
        match &self.bus {
            Cps3BoardBus::Split(bus) => bus.dump_simm_lanes(),
            Cps3BoardBus::Unified(_) => Vec::new(),
        }
    }

    /// Attaches the CPS-3 WD33C93 + CD-ROM to the split main-CPU bus (CD research only).
    pub fn attach_scsi_cd(&mut self, image: crate::scsi_cd::Cps3CdImageHandle) -> bool {
        match &mut self.bus {
            Cps3BoardBus::Split(bus) => {
                bus.attach_scsi_cd(image);
                true
            }
            Cps3BoardBus::Unified(_) => false,
        }
    }

    pub fn scsi_cd(&self) -> Option<&crate::scsi_cd::Cps3Wd33c93> {
        match &self.bus {
            Cps3BoardBus::Split(bus) => bus.scsi_cd(),
            Cps3BoardBus::Unified(_) => None,
        }
    }

    pub const fn sh2_block_cache_enabled(&self) -> bool {
        self.block_cache.is_enabled()
    }

    pub const fn sh2_block_cache_stats(&self) -> Sh2BlockCacheStats {
        self.block_cache.stats()
    }

    /// Returns the bounded SH7604 CCR state for a board created from explicit CPS-3 views.
    ///
    /// Direct synthetic program fixtures have no on-chip CCR segment and return `None`.
    pub fn sh7604_ccr_state(&self) -> Option<Cps3Sh7604CcrState> {
        self.bus.sh7604_ccr_state()
    }

    /// Returns the bounded SH7604 WTCNT state for a board created from explicit CPS-3 views.
    ///
    /// Direct synthetic program fixtures have no on-chip WTCNT segment and return `None`.
    pub fn sh7604_wtcnt_state(&self) -> Option<Cps3Sh7604WtcntState> {
        self.bus.sh7604_wtcnt_state()
    }

    /// Returns the bounded SH7604 FMR/SBYCR state for a board created from explicit CPS-3 views.
    ///
    /// Direct synthetic program fixtures have no on-chip FMR/SBYCR segment and return `None`.
    pub fn sh7604_fmr_sbycr_state(&self) -> Option<Cps3Sh7604FmrSbycrState> {
        self.bus.sh7604_fmr_sbycr_state()
    }

    /// Returns the bounded SH7604 BSC state for a board created from explicit CPS-3 views.
    ///
    /// Direct synthetic program fixtures have no on-chip BSC segment and return `None`.
    pub fn sh7604_bsc_state(&self) -> Option<Cps3Sh7604BscState> {
        self.bus.sh7604_bsc_state()
    }

    /// Returns the bounded SH7604 ICR state for an explicit CPS-3 board.
    ///
    /// Direct synthetic program fixtures have no on-chip ICR segment and return `None`.
    pub fn sh7604_intc_state(&self) -> Option<Cps3Sh7604IntcState> {
        self.bus.sh7604_intc_state()
    }

    /// Returns the SH7604 DMAC register checkpoint for explicit CPS-3 views.
    ///
    /// Direct synthetic program fixtures have no on-chip DMAC segment and return `None`. A
    /// checkpoint records register-visible state only; it is not a transfer history or timing log.
    pub fn sh7604_dmac_state(&self) -> Option<Cps3Sh7604DmacState> {
        self.bus.sh7604_dmac_state()
    }

    /// Returns the sprite-list DMA checkpoint for a board created from explicit CPS-3 views.
    ///
    /// Direct synthetic program fixtures have no CPS-3 PPU segment and return `None`.
    pub fn ppu_state(&self) -> Option<Cps3PpuState> {
        self.bus.ppu_state()
    }

    /// Borrows the explicit board's DMA-latched PPU data for one renderer pass.
    ///
    /// Direct synthetic fixtures have no CPS-3 PPU segment and return `None`.
    pub fn ppu_render_view(&self) -> Option<Cps3PpuRenderView<'_>> {
        self.bus.ppu_render_view()
    }

    /// Returns sound-register state for a board created from explicit CPS-3 views.
    ///
    /// Direct synthetic program fixtures have no CPS-3 sound segment and return `None`.
    pub fn sound_state(&self) -> Option<Cps3SoundState> {
        self.bus.sound_state()
    }

    /// Writes the research mixer's advanced voice cursors back into the sound device; boards
    /// without a CPS-3 sound segment ignore it.
    pub(crate) fn store_sound_voice_cursors(
        &mut self,
        cursors: [(u32, u32); crate::sound::CPS3_SOUND_VOICE_COUNT],
    ) {
        self.bus.store_sound_voice_cursors(cursors);
    }

    /// Reads one signed research-audio sample from the flat graphics-source window.
    pub fn read_research_audio_sample_i8(&self, graphics_source_offset: u32) -> Option<i8> {
        self.bus
            .read_research_audio_sample_i8(graphics_source_offset)
    }

    /// Returns digital-input and cabinet-output state for explicit CPS-3 views.
    pub fn io_state(&self) -> Option<Cps3IoState> {
        self.bus.io_state()
    }

    /// Returns the caller-owned persistent EEPROM image for an explicit CPS-3 board.
    ///
    /// Direct synthetic program fixtures have no CPS-3 EEPROM aperture and return `None`.
    pub fn eeprom_storage(&self) -> Option<Cps3EepromStorage> {
        self.bus.eeprom_storage()
    }

    /// Replaces the caller-owned persistent EEPROM image for an explicit CPS-3 board.
    ///
    /// This is not a board reset and does not change volatile proxy state. It returns `false` for
    /// direct synthetic program fixtures that have no CPS-3 EEPROM aperture.
    pub fn replace_eeprom_storage(&mut self, storage: Cps3EepromStorage) -> bool {
        self.bus.replace_eeprom_storage(storage)
    }

    /// Returns trace-only WD33C93 diagnostics for an explicit CPS-3 board.
    ///
    /// Direct synthetic program fixtures have no CPS-3 SCSI aperture and return `None`. A record
    /// identifies an unsupported access; it is not a controller state checkpoint or a response.
    pub fn scsi_trace_state(&self) -> Option<Cps3ScsiTraceState> {
        self.bus.scsi_trace_state()
    }

    /// Returns score-screen register state for explicit CPS-3 views.
    pub fn score_screen_state(&self) -> Option<Cps3ScoreScreenState> {
        self.bus.score_screen_state()
    }

    /// Borrows compact score-screen state for one renderer pass.
    ///
    /// Direct synthetic fixtures have no score-screen segment and return `None`.
    pub fn score_screen_render_view(&self) -> Option<Cps3ScoreScreenRenderView<'_>> {
        self.bus.score_screen_render_view()
    }

    /// Returns interrupt-acknowledge counters for explicit CPS-3 views.
    pub fn irq_ack_state(&self) -> Option<Cps3IrqAckState> {
        self.bus.irq_ack_state()
    }

    /// Returns IRQ-source latches for explicit CPS-3 views, without SH7604 delivery state.
    ///
    /// Direct synthetic fixtures have no mapped CPS-3 source-latch state and return `None`.
    pub fn irq_state(&self) -> Option<Cps3IrqState> {
        self.bus.irq_state()
    }

    /// Returns caller-driven phase within the initial reference video profile.
    ///
    /// Direct synthetic fixtures have no CPS-3 video timing state and return `None`.
    pub fn reference_video_timing_state(&self) -> Option<Cps3ReferenceVideoTimingState> {
        self.bus.reference_video_timing_state()
    }

    /// Replaces both active-low digital input ports on an explicit CPS-3 board.
    ///
    /// Returns `false` for direct synthetic fixtures that have no CPS-3 I/O segment.
    pub fn set_inputs(&mut self, inputs: u32, extra_inputs: u32) -> bool {
        self.bus.set_inputs(inputs, extra_inputs)
    }

    /// Maps standard two-player cabinet controls to this board's active-low input ports.
    ///
    /// Returns `false` for direct synthetic fixtures that have no CPS-3 I/O segment.
    pub fn set_cabinet_input(&mut self, input: Cps3CabinetInput) -> bool {
        let ports = input.to_active_low_ports();
        self.set_inputs(ports.inputs(), ports.extra_inputs())
    }

    /// Returns bounded diagnostics for the exact unselected PPU data-bus range.
    ///
    /// Direct synthetic program fixtures have no CPS-3 PPU segment and return `None`.
    pub fn unselected_ppu_bus_state(&self) -> Option<Cps3UnselectedPpuBusState> {
        self.bus.unselected_ppu_bus_state()
    }

    /// Returns bounded diagnostics for the exact unselected I/O data-bus range.
    ///
    /// Direct synthetic program fixtures have no CPS-3 I/O segment and return `None`.
    pub fn unselected_io_bus_state(&self) -> Option<Cps3UnselectedIoBusState> {
        self.bus.unselected_io_bus_state()
    }

    /// Returns bounded diagnostics for the exact unselected `0x05150000..=0x05150003` range.
    pub fn unselected_0515_bus_state(&self) -> Option<Cps3UnselectedIoBusState> {
        self.bus.unselected_0515_bus_state()
    }

    /// Returns bounded diagnostics for writes discarded by an explicit boot-ROM mapping.
    ///
    /// Direct synthetic program fixtures have no raw boot-ROM mapping and return `None`.
    pub fn boot_rom_write_state(&self) -> Option<Cps3BootRomWriteState> {
        self.bus.boot_rom_write_state()
    }

    /// Advances PPU DMA completion events by caller-supplied board time.
    ///
    /// Returns `false` for direct synthetic fixtures that do not own CPS-3 PPU state.
    pub fn advance_ppu_time(&mut self, elapsed_microseconds: u32) -> bool {
        self.bus.advance_ppu_time(elapsed_microseconds)
    }

    /// Latches IRQ12 for one caller-observed VBlank rising edge on an explicit CPS-3 board.
    ///
    /// Returns `false` for direct synthetic fixtures that have no CPS-3 source latches.
    pub fn signal_vblank_rising(&mut self) -> bool {
        self.bus.signal_vblank_rising()
    }

    /// Advances the initial mature-oracle video profile by caller-supplied reference ticks.
    ///
    /// Returns whether an explicit CPS-3 board owns that timing state; it does not report whether
    /// this particular advance crossed VBlank. Direct synthetic fixtures return `false`.
    pub fn advance_reference_video_ticks(&mut self, ticks: u64) -> bool {
        self.bus.advance_reference_video_ticks(ticks)
    }

    /// Inspects a byte in the explicitly supplied RAM mapping.
    pub fn ram_byte(&self, address: u32) -> Result<u8, Cps3BusError> {
        self.bus.ram_byte(address)
    }

    /// Research-only host poke into the explicitly supplied RAM mapping.
    pub fn poke_ram_byte(&mut self, address: u32, value: u8) -> Result<(), Cps3BusError> {
        Sh2Bus::write_u8(&mut self.bus, address, value)
    }

    /// Research-only host poke (16-bit word) through the main bus.
    pub fn poke_bus_u16(&mut self, address: u32, value: u16) -> Result<(), Cps3BusError> {
        Sh2Bus::write_u16(&mut self.bus, address, value, lgemu_sh2::Sh2Endianness::Big).map(|_| ())
    }

    /// Research-only write watch for the sfiii3n busy-wait work-RAM control block.
    pub fn work_ram_watch_state(&self) -> Option<&crate::Cps3WorkRamWatchState> {
        self.bus.work_ram_watch_state()
    }
}

#[derive(Clone)]
enum Cps3BoardBus {
    Unified(Cps3MappedBus),
    Split(Box<Cps3MainCpuBus>),
}

impl Cps3BoardBus {
    fn program_contains_instruction(&self, address: u32) -> bool {
        match self {
            Self::Unified(bus) => bus.program_contains_instruction(address),
            Self::Split(bus) => bus.opcode_contains_instruction(address),
        }
    }

    fn boot_vectors(&self) -> Result<Cps3BootVectors, Cps3MainCpuError> {
        let Self::Split(bus) = self else {
            return Err(Cps3MainCpuError::ResetBootVectorsRequireOpcodeView);
        };

        let entry_point = bus.opcode_u32_be(CPS3_BOOT_FLASH_BASE_ADDRESS).ok_or(
            Cps3MainCpuError::ResetBootVectorOutsideOpcodeView {
                vector_address: CPS3_BOOT_FLASH_BASE_ADDRESS,
            },
        )?;
        let stack_pointer = bus.opcode_u32_be(CPS3_RESET_STACK_VECTOR_ADDRESS).ok_or(
            Cps3MainCpuError::ResetBootVectorOutsideOpcodeView {
                vector_address: CPS3_RESET_STACK_VECTOR_ADDRESS,
            },
        )?;
        Ok(Cps3BootVectors {
            entry_point,
            stack_pointer,
        })
    }

    fn accepts_initial_stack_pointer(&self, stack_pointer: u32) -> bool {
        match self {
            Self::Unified(_) => false,
            Self::Split(bus) => bus.accepts_initial_stack_pointer(stack_pointer),
        }
    }

    fn sh7604_ccr_state(&self) -> Option<Cps3Sh7604CcrState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.sh7604_ccr_state()),
        }
    }

    fn sh7604_wtcnt_state(&self) -> Option<Cps3Sh7604WtcntState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.sh7604_wtcnt_state()),
        }
    }

    fn sh7604_fmr_sbycr_state(&self) -> Option<Cps3Sh7604FmrSbycrState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.sh7604_fmr_sbycr_state()),
        }
    }

    fn sh7604_bsc_state(&self) -> Option<Cps3Sh7604BscState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.sh7604_bsc_state()),
        }
    }

    fn sh7604_intc_state(&self) -> Option<Cps3Sh7604IntcState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.sh7604_intc_state()),
        }
    }

    fn sh7604_dmac_state(&self) -> Option<Cps3Sh7604DmacState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.sh7604_dmac_state()),
        }
    }

    fn ppu_state(&self) -> Option<Cps3PpuState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.ppu_state()),
        }
    }

    fn ppu_render_view(&self) -> Option<Cps3PpuRenderView<'_>> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.ppu_render_view()),
        }
    }

    fn sound_state(&self) -> Option<Cps3SoundState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.sound_state()),
        }
    }

    fn read_research_audio_sample_i8(&self, graphics_source_offset: u32) -> Option<i8> {
        match self {
            Self::Split(bus) => bus.read_research_audio_sample_i8(graphics_source_offset),
            _ => None,
        }
    }

    fn store_sound_voice_cursors(
        &mut self,
        cursors: [(u32, u32); crate::sound::CPS3_SOUND_VOICE_COUNT],
    ) {
        if let Self::Split(bus) = self {
            bus.store_sound_voice_cursors(cursors);
        }
    }

    fn io_state(&self) -> Option<Cps3IoState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.io_state()),
        }
    }

    fn eeprom_storage(&self) -> Option<Cps3EepromStorage> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.eeprom_storage()),
        }
    }

    fn replace_eeprom_storage(&mut self, storage: Cps3EepromStorage) -> bool {
        match self {
            Self::Unified(_) => false,
            Self::Split(bus) => {
                bus.replace_eeprom_storage(storage);
                true
            }
        }
    }

    fn scsi_trace_state(&self) -> Option<Cps3ScsiTraceState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.scsi_trace_state()),
        }
    }

    fn score_screen_state(&self) -> Option<Cps3ScoreScreenState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.score_screen_state()),
        }
    }

    fn score_screen_render_view(&self) -> Option<Cps3ScoreScreenRenderView<'_>> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.score_screen_render_view()),
        }
    }

    fn irq_ack_state(&self) -> Option<Cps3IrqAckState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.irq_ack_state()),
        }
    }

    fn irq_state(&self) -> Option<Cps3IrqState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.irq_state()),
        }
    }

    fn reference_video_timing_state(&self) -> Option<Cps3ReferenceVideoTimingState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.reference_video_timing_state()),
        }
    }

    fn resolve_pending_irl(&self) -> Cps3Sh7604InterruptResolution {
        match self {
            Self::Unified(_) => Cps3Sh7604InterruptResolution::None,
            Self::Split(bus) => bus.resolve_pending_irl(),
        }
    }

    fn set_inputs(&mut self, inputs: u32, extra_inputs: u32) -> bool {
        match self {
            Self::Unified(_) => false,
            Self::Split(bus) => {
                bus.set_inputs(inputs, extra_inputs);
                true
            }
        }
    }

    fn unselected_ppu_bus_state(&self) -> Option<Cps3UnselectedPpuBusState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.unselected_ppu_bus_state()),
        }
    }

    fn unselected_io_bus_state(&self) -> Option<Cps3UnselectedIoBusState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.unselected_io_bus_state()),
        }
    }

    fn unselected_0515_bus_state(&self) -> Option<Cps3UnselectedIoBusState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.unselected_0515_bus_state()),
        }
    }

    fn boot_rom_write_state(&self) -> Option<Cps3BootRomWriteState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.boot_rom_write_state()),
        }
    }

    fn clear_last_unmapped_access(&mut self) {
        if let Self::Split(bus) = self {
            bus.clear_last_unmapped_access();
        }
    }

    fn last_unmapped_access(&self) -> Option<Cps3UnmappedBusAccess> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => bus.last_unmapped_access(),
        }
    }

    #[inline]
    fn block_break_generation(&self) -> u64 {
        match self {
            Self::Unified(_) => 0,
            Self::Split(bus) => bus.block_break_generation(),
        }
    }

    fn set_research_instruction_pc(&mut self, pc: Option<u32>) {
        if let Self::Split(bus) = self {
            bus.set_research_instruction_pc(pc);
        }
    }

    fn work_ram_watch_state(&self) -> Option<&crate::Cps3WorkRamWatchState> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.work_ram_watch_state()),
        }
    }

    fn advance_ppu_time(&mut self, elapsed_microseconds: u32) -> bool {
        match self {
            Self::Unified(_) => false,
            Self::Split(bus) => {
                bus.advance_ppu_time(elapsed_microseconds);
                true
            }
        }
    }

    fn signal_vblank_rising(&mut self) -> bool {
        match self {
            Self::Unified(_) => false,
            Self::Split(bus) => {
                bus.signal_vblank_rising();
                true
            }
        }
    }

    fn advance_reference_video_ticks(&mut self, ticks: u64) -> bool {
        match self {
            Self::Unified(_) => false,
            Self::Split(bus) => {
                bus.advance_reference_video_ticks(ticks);
                true
            }
        }
    }

    /// Starts deferring reference-clocked time on split boards; `false` for unified fixtures,
    /// which keep per-instruction advancing.
    fn begin_clocked_interval(&mut self, clock: Cps3ReferenceBoardClock) -> bool {
        match self {
            Self::Unified(_) => false,
            Self::Split(bus) => {
                bus.begin_clocked_interval(clock);
                true
            }
        }
    }

    #[inline]
    fn defer_core_cycles(&mut self, core_cycles: u8) {
        if let Self::Split(bus) = self {
            bus.defer_core_cycles(core_cycles);
        }
    }

    fn finish_clocked_interval(&mut self) -> Option<Cps3ClockedIntervalTotals> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.finish_clocked_interval()),
        }
    }

    fn advance_reference_video_ticks_with_edge(&mut self, ticks: u64) -> Option<bool> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => Some(bus.advance_reference_video_ticks_with_edge(ticks)),
        }
    }

    fn ram_byte(&self, address: u32) -> Result<u8, Cps3BusError> {
        match self {
            Self::Unified(bus) => bus.ram_byte(address),
            Self::Split(bus) => bus.ram_byte(address),
        }
    }
}

impl Sh2Bus for Cps3BoardBus {
    type Error = Cps3BusError;

    #[inline(always)]
    fn code_cache_epoch(&self) -> Option<u64> {
        match self {
            Self::Unified(_) => None,
            Self::Split(bus) => bus.code_cache_epoch(),
        }
    }

    #[inline(always)]
    fn code_cacheable(&self, address: u32) -> bool {
        match self {
            Self::Unified(_) => false,
            Self::Split(bus) => bus.code_cacheable(address),
        }
    }

    fn fetch_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        match self {
            Self::Unified(bus) => bus.fetch_u8(address),
            Self::Split(bus) => bus.fetch_u8(address),
        }
    }

    #[inline(always)]
    fn fetch_u16(
        &mut self,
        address: u32,
        endianness: Sh2Endianness,
    ) -> Result<Option<u16>, Self::Error> {
        match self {
            Self::Unified(_) => Ok(None),
            Self::Split(bus) => bus.fetch_u16(address, endianness),
        }
    }

    #[inline(always)]
    fn read_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        match self {
            Self::Unified(bus) => bus.read_u8(address),
            Self::Split(bus) => match bus.read_fast::<1>(address) {
                Some(bytes) => Ok(bytes[0]),
                None => bus.read_u8(address),
            },
        }
    }

    fn locked_test_and_set_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        match self {
            Self::Unified(bus) => bus.locked_test_and_set_u8(address),
            Self::Split(bus) => bus.locked_test_and_set_u8(address),
        }
    }

    #[inline(always)]
    fn read_u16(
        &mut self,
        address: u32,
        endianness: Sh2Endianness,
    ) -> Result<Option<u16>, Self::Error> {
        match self {
            Self::Unified(_) => Ok(None),
            Self::Split(bus) => match bus.read_fast::<2>(address) {
                Some(bytes) => Ok(Some(match endianness {
                    Sh2Endianness::Big => u16::from_be_bytes(bytes),
                    Sh2Endianness::Little => u16::from_le_bytes(bytes),
                })),
                None => bus.read_u16(address, endianness),
            },
        }
    }

    #[inline(always)]
    fn read_u32(
        &mut self,
        address: u32,
        endianness: Sh2Endianness,
    ) -> Result<Option<u32>, Self::Error> {
        match self {
            Self::Unified(_) => Ok(None),
            Self::Split(bus) => match bus.read_fast::<4>(address) {
                Some(bytes) => Ok(Some(match endianness {
                    Sh2Endianness::Big => u32::from_be_bytes(bytes),
                    Sh2Endianness::Little => u32::from_le_bytes(bytes),
                })),
                None => bus.read_u32(address, endianness),
            },
        }
    }

    #[inline(always)]
    fn write_u8(&mut self, address: u32, value: u8) -> Result<(), Self::Error> {
        match self {
            Self::Unified(bus) => bus.write_u8(address, value),
            Self::Split(bus) => {
                if bus.write_fast(address, &[value]) {
                    Ok(())
                } else {
                    bus.write_u8(address, value)
                }
            }
        }
    }

    #[inline(always)]
    fn write_u16(
        &mut self,
        address: u32,
        value: u16,
        endianness: Sh2Endianness,
    ) -> Result<bool, Self::Error> {
        match self {
            Self::Unified(_) => Ok(false),
            Self::Split(bus) => {
                let bytes = match endianness {
                    Sh2Endianness::Big => value.to_be_bytes(),
                    Sh2Endianness::Little => value.to_le_bytes(),
                };
                if bus.write_fast(address, &bytes) {
                    Ok(true)
                } else {
                    bus.write_u16(address, value, endianness)
                }
            }
        }
    }

    #[inline(always)]
    fn write_u32(
        &mut self,
        address: u32,
        value: u32,
        endianness: Sh2Endianness,
    ) -> Result<bool, Self::Error> {
        match self {
            Self::Unified(_) => Ok(false),
            Self::Split(bus) => {
                let bytes = match endianness {
                    Sh2Endianness::Big => value.to_be_bytes(),
                    Sh2Endianness::Little => value.to_le_bytes(),
                };
                if bus.write_fast(address, &bytes) {
                    Ok(true)
                } else {
                    bus.write_u32(address, value, endianness)
                }
            }
        }
    }
}
