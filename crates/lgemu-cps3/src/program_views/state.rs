use super::*;
use crate::state::{Cps3StateError, require};

#[derive(langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3MainCpuBusState {
    program_views: Cps3ProgramViewsState,
    ram: Cps3WritableRam,
    fram: Cps3WritableRam,
    eeprom: Cps3Eeprom,
    scsi_trace: Cps3ScsiTraceState,
    sh7604_ccr: Cps3Sh7604Ccr,
    sh7604_wtcnt: Cps3Sh7604Wtcnt,
    sh7604_frt: Cps3Sh7604Frt,
    sh7604_fmr_sbycr: Cps3Sh7604FmrSbycr,
    sh7604_dmac: Cps3Sh7604Dmac,
    sh7604_bsc: Cps3Sh7604Bsc,
    sh7604_intc: Cps3Sh7604Intc,
    sh7604_startup_handshake: Cps3Sh7604StartupHandshake,
    ppu: Cps3Ppu,
    reference_video_timing: Cps3ReferenceVideoTiming,
    sound: Cps3Sound,
    io: Cps3Io,
    score_screen: Cps3ScoreScreen,
    irq_acks: Cps3IrqAcks,
    irq_lines: Cps3IrqLines,
    unselected_ppu_bus: Cps3UnselectedPpuBusState,
    unselected_io_bus: Cps3UnselectedIoBusState,
    unselected_0515_bus: Cps3UnselectedIoBusState,
    observed_score_screen_read_bus: Cps3UnselectedIoBusState,
    boot_rom_writes: Cps3BootRomWriteState,
    work_ram_watch: Cps3WorkRamWatchState,
    research_instruction_pc: Option<u32>,
    last_unmapped_access: Option<Cps3UnmappedBusAccess>,
    cache_ram: Option<crate::cache_ram::Cps3CacheRamState>,
    scsi_cd: Option<crate::scsi_cd::Cps3Wd33c93State>,
}

#[derive(langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
struct Cps3ProgramViewsState {
    content_identity: [u8; 32],
    program_flash: Vec<crate::program_flash::Cps3ProgramFlashState>,
    graphics_flash: Option<crate::graphics_flash::Cps3GraphicsFlashState>,
}

impl Cps3MainCpuBus {
    pub(crate) fn capture_state(&self) -> Cps3MainCpuBusState {
        let Self {
            program_views,
            ram,
            fram,
            eeprom,
            scsi_trace,
            scsi_cd,
            sh7604_ccr,
            sh7604_wtcnt,
            sh7604_frt,
            sh7604_fmr_sbycr,
            sh7604_dmac,
            sh7604_bsc,
            sh7604_intc,
            sh7604_startup_handshake,
            ppu,
            reference_video_timing,
            sound,
            io,
            score_screen,
            irq_acks,
            irq_lines,
            unselected_ppu_bus,
            unselected_io_bus,
            unselected_0515_bus,
            observed_score_screen_read_bus,
            boot_rom_writes,
            work_ram_watch,
            research_instruction_pc,
            last_unmapped_access,
            cache_ram,
            ram_fast_path: _,
            flash_fetch_fast: _,
            // Host-only block-cache epoch; restore advances flash generations instead.
            code_epoch_extra: _,
            block_break_generation: _,
            deferred_clock,
        } = self;
        debug_assert_eq!(
            deferred_clock.pending_cycles, 0,
            "bus state is captured only between clocked intervals"
        );
        Cps3MainCpuBusState {
            program_views: Cps3ProgramViewsState {
                content_identity: program_views.content_identity_sha256,
                program_flash: program_views
                    .program_flash_views
                    .iter()
                    .map(|view| view.flash.capture_state())
                    .collect(),
                graphics_flash: program_views
                    .graphics_flash
                    .as_ref()
                    .map(|flash| flash.capture_state()),
            },
            ram: ram.clone(),
            fram: fram.clone(),
            eeprom: eeprom.clone(),
            scsi_trace: *scsi_trace,
            scsi_cd: scsi_cd
                .as_ref()
                .map(|controller| controller.capture_state()),
            sh7604_ccr: sh7604_ccr.clone(),
            sh7604_wtcnt: sh7604_wtcnt.clone(),
            sh7604_frt: sh7604_frt.clone(),
            sh7604_fmr_sbycr: sh7604_fmr_sbycr.clone(),
            sh7604_dmac: sh7604_dmac.clone(),
            sh7604_bsc: sh7604_bsc.clone(),
            sh7604_intc: sh7604_intc.clone(),
            sh7604_startup_handshake: sh7604_startup_handshake.clone(),
            ppu: ppu.clone(),
            reference_video_timing: reference_video_timing.clone(),
            sound: sound.clone(),
            io: io.clone(),
            score_screen: score_screen.clone(),
            irq_acks: irq_acks.clone(),
            irq_lines: irq_lines.clone(),
            unselected_ppu_bus: *unselected_ppu_bus,
            unselected_io_bus: *unselected_io_bus,
            unselected_0515_bus: *unselected_0515_bus,
            observed_score_screen_read_bus: *observed_score_screen_read_bus,
            boot_rom_writes: *boot_rom_writes,
            work_ram_watch: work_ram_watch.clone(),
            research_instruction_pc: *research_instruction_pc,
            last_unmapped_access: *last_unmapped_access,
            cache_ram: cache_ram.as_ref().map(|cache| cache.capture_state()),
        }
    }
    pub(crate) fn restore_state(
        &mut self,
        state: Cps3MainCpuBusState,
    ) -> Result<(), Cps3StateError> {
        self.deferred_clock = Default::default();
        require(
            state.program_views.content_identity == self.program_views.content_identity_sha256,
            "state belongs to different ROM content",
        )?;
        require(
            state.program_views.program_flash.len() == self.program_views.program_flash_views.len(),
            "program flash mapping count",
        )?;
        require(
            state.program_views.graphics_flash.is_some()
                == self.program_views.graphics_flash.is_some(),
            "graphics flash mapping",
        )?;
        require(
            state.cache_ram.is_some() == self.cache_ram.is_some(),
            "cache RAM mapping",
        )?;
        require(
            state.scsi_cd.is_some() == self.scsi_cd.is_some(),
            "SCSI CD attachment",
        )?;
        state.ram.validate_mapping(&self.ram)?;
        state.fram.validate_mapping(&self.fram)?;
        state.ppu.validate_state()?;
        state.score_screen.validate_state()?;
        require(
            state.reference_video_timing.state().tick_in_frame()
                < crate::CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME,
            "video clock phase",
        )?;
        require(
            state.work_ram_watch.first_writes.len() <= 32
                && state.work_ram_watch.flag_slot_writes.len() <= 32
                && state.work_ram_watch.progress_slot_writes.len() <= 32
                && state.work_ram_watch.r14_block_writes.len() <= 96,
            "work RAM diagnostics capacity",
        )?;
        for (view, flash) in self
            .program_views
            .program_flash_views
            .iter_mut()
            .zip(state.program_views.program_flash)
        {
            view.invalidate_cpu_word_cache();
            view.flash.restore_state(flash)?;
        }
        if let (Some(flash), Some(saved)) = (
            &mut self.program_views.graphics_flash,
            state.program_views.graphics_flash,
        ) {
            flash.restore_state(saved)?;
        }
        if let (Some(cache), Some(saved)) = (&mut self.cache_ram, state.cache_ram) {
            cache.restore_state(saved)?;
        }
        self.ram = state.ram;
        self.fram = state.fram;
        self.eeprom = state.eeprom;
        self.scsi_trace = state.scsi_trace;
        if let (Some(controller), Some(saved)) = (self.scsi_cd.as_deref_mut(), state.scsi_cd) {
            controller
                .restore_state(saved)
                .map_err(Cps3StateError::Invalid)?;
        }
        self.sh7604_ccr = state.sh7604_ccr;
        self.sh7604_wtcnt = state.sh7604_wtcnt;
        self.sh7604_frt = state.sh7604_frt;
        self.sh7604_fmr_sbycr = state.sh7604_fmr_sbycr;
        self.sh7604_dmac = state.sh7604_dmac;
        self.sh7604_bsc = state.sh7604_bsc;
        self.sh7604_intc = state.sh7604_intc;
        self.sh7604_startup_handshake = state.sh7604_startup_handshake;
        self.ppu = state.ppu;
        self.reference_video_timing = state.reference_video_timing;
        self.sound = state.sound;
        self.io = state.io;
        self.score_screen = state.score_screen;
        self.irq_acks = state.irq_acks;
        self.irq_lines = state.irq_lines;
        self.unselected_ppu_bus = state.unselected_ppu_bus;
        self.unselected_io_bus = state.unselected_io_bus;
        self.unselected_0515_bus = state.unselected_0515_bus;
        self.observed_score_screen_read_bus = state.observed_score_screen_read_bus;
        self.boot_rom_writes = state.boot_rom_writes;
        self.work_ram_watch = state.work_ram_watch;
        self.research_instruction_pc = state.research_instruction_pc;
        self.last_unmapped_access = state.last_unmapped_access;
        Ok(())
    }
}
