//! Development-only CPS-3 no-CD research session.
//!
//! This module consumes a compiled, already verified no-CD media binding. It
//! neither discovers archives nor registers a product board. The session gives
//! host code one stable place to apply cabinet input, advance the existing
//! bounded board clocks, and inspect render state without granting a product
//! launch route.

mod state;

use std::{error::Error, fmt};

use lgemu_sh2::Sh2Endianness;

use arcade_set_media::{ResolvedArcadeSet, ResolvedRom};

use crate::{
    CPS3_EEPROM_STORAGE_BYTE_LEN, CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME,
    CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES, Cps3ArchiveMember, Cps3CabinetInput, Cps3EepromStorage,
    Cps3ExecutionInterval, Cps3InstalledMedia, Cps3InstalledMediaManifest, Cps3MainCpuBoard,
    Cps3MainCpuBusError, Cps3MemoryMapError, Cps3NoCdResearchBoundMedia, Cps3NoCdResearchError,
    Cps3OpcodeImage, Cps3PpuRenderView, Cps3PpuState, Cps3ProgramViews, Cps3RawDataMapping,
    Cps3RawDataSource, Cps3ReferenceBoardClock, Cps3ResearchTimeSlice, Cps3ScoreScreenRenderView,
    Cps3SimmLaneMember, Cps3SimmLocation, Cps3SpritePreviewRenderReport, Cps3SpritePreviewRenderer,
    Cps3WritableRam,
    research_audio::{
        CPS3_RESEARCH_AUDIO_SAMPLES_PER_FRAME, Cps3ResearchAudioError, Cps3ResearchAudioMixer,
    },
};

pub const CPS3_NO_CD_RESEARCH_SESSION_DRIVER_CONTRACT_ID: &str =
    "langameos.cps3.no-cd-research-session-driver.v1";

/// Instruction quantum used by [`Cps3NoCdResearchSession::run_frame`] between VBlank polls.
pub const CPS3_NO_CD_RESEARCH_FRAME_STEP_INSTRUCTION_BUDGET: u32 = 25_000;
/// Safety cap on development steps inside one [`Cps3NoCdResearchSession::run_frame`] call.
pub const CPS3_NO_CD_RESEARCH_FRAME_MAX_STEPS: u32 = 10_000;

const CPS3_NO_CD_RESEARCH_SLEEP_WAKE_PPU_MICROSECONDS: u32 = 16_667;

/// Availability of one no-CD development-session capability.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps3NoCdResearchSessionCapabilityStatus {
    /// Available to the authorized local product path; compatibility evidence stays separate.
    LocalProduct,
    /// Available only inside this bounded research session.
    ResearchOnly,
    /// Deliberately not implemented.
    Unsupported,
    /// Reserved for the product boundary and intentionally not exposed here.
    ProductDenied,
}

/// Fixed capability policy for the no-CD development session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps3NoCdResearchSessionCapabilities {
    pub step: Cps3NoCdResearchSessionCapabilityStatus,
    pub cabinet_input: Cps3NoCdResearchSessionCapabilityStatus,
    pub ppu_render_view: Cps3NoCdResearchSessionCapabilityStatus,
    pub score_screen_render_view: Cps3NoCdResearchSessionCapabilityStatus,
    /// Sprite-only diagnostic RGBA preview; this is not a complete CPS-3 frame.
    pub sprite_preview_rgba: Cps3NoCdResearchSessionCapabilityStatus,
    /// Research framebuffer publish path: opaque sprite/tilemap preview plus SS/FG overlay.
    /// Research composite only - not a product CPS-3 frame.
    pub rgba_framebuffer: Cps3NoCdResearchSessionCapabilityStatus,
    /// Research stereo PCM publish path (independent HLE mixer; not product audio).
    pub stereo_audio: Cps3NoCdResearchSessionCapabilityStatus,
    pub save_state: Cps3NoCdResearchSessionCapabilityStatus,
    pub rollback: Cps3NoCdResearchSessionCapabilityStatus,
    pub room: Cps3NoCdResearchSessionCapabilityStatus,
    pub product_launch: Cps3NoCdResearchSessionCapabilityStatus,
}

pub const CPS3_NO_CD_RESEARCH_SESSION_CAPABILITIES: Cps3NoCdResearchSessionCapabilities =
    Cps3NoCdResearchSessionCapabilities {
        step: Cps3NoCdResearchSessionCapabilityStatus::ResearchOnly,
        cabinet_input: Cps3NoCdResearchSessionCapabilityStatus::ResearchOnly,
        ppu_render_view: Cps3NoCdResearchSessionCapabilityStatus::ResearchOnly,
        score_screen_render_view: Cps3NoCdResearchSessionCapabilityStatus::ResearchOnly,
        sprite_preview_rgba: Cps3NoCdResearchSessionCapabilityStatus::ResearchOnly,
        rgba_framebuffer: Cps3NoCdResearchSessionCapabilityStatus::ResearchOnly,
        stereo_audio: Cps3NoCdResearchSessionCapabilityStatus::ResearchOnly,
        save_state: Cps3NoCdResearchSessionCapabilityStatus::LocalProduct,
        rollback: Cps3NoCdResearchSessionCapabilityStatus::Unsupported,
        room: Cps3NoCdResearchSessionCapabilityStatus::Unsupported,
        product_launch: Cps3NoCdResearchSessionCapabilityStatus::LocalProduct,
    };

/// The explicit timing source used by one no-CD development step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps3NoCdResearchSessionStepTiming {
    /// The bounded PPU and reference-video clocks advanced from retired SH-2 minimum core cycles.
    Clocked {
        minimum_core_cycles_elapsed: u32,
        ppu_elapsed_microseconds: u32,
        reference_video_ticks: u64,
    },
    /// A sleeping SH-2 received one explicit VBlank wake boundary before one attempted instruction.
    VblankWakeBoundary {
        ppu_elapsed_microseconds: u32,
        reference_video_ticks: u64,
    },
}

/// Result of one no-CD development step.
///
/// A step is not a physical video frame. It either advances existing bounded
/// timers from retired SH-2 minimum core cycles or, when necessary, applies
/// one explicit VBlank wake boundary to a sleeping SH-2.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps3NoCdResearchSessionStepSummary {
    pub step: u64,
    pub execution: Cps3ExecutionInterval,
    pub ppu_timing_available: bool,
    pub reference_video_timing_available: bool,
    pub vblank_risen: bool,
    pub timing: Cps3NoCdResearchSessionStepTiming,
}

/// Summary returned after one research frame publishes video and stereo audio together.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps3NoCdResearchSessionFrameSummary {
    pub frame: u64,
    pub steps: u32,
    pub last_step: Cps3NoCdResearchSessionStepSummary,
    pub sprite_preview: Cps3SpritePreviewRenderReport,
    pub stereo_sample_frames: usize,
}

/// Non-persistent SH-2 register checkpoint for a no-CD research session.
///
/// This contains CPU control state only. It intentionally excludes program,
/// media, security, RAM, PPU, audio, and save-state data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps3NoCdResearchSessionCpuCheckpoint {
    pub pc: u32,
    pub pr: u32,
    pub gbr: u32,
    pub vbr: u32,
    pub status_register: u32,
    pub mach: u32,
    pub macl: u32,
    pub registers: [u32; 16],
    pub instructions_retired: u64,
    pub sleeping: bool,
}

/// Observable lifecycle of a no-CD development session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps3NoCdResearchSessionStatus {
    Prepared,
    Stepped { step: u64 },
    TerminalFault,
}

#[derive(Debug)]
pub enum Cps3NoCdResearchSessionError {
    ProgramViews(Cps3NoCdResearchError),
    WorkRam(Cps3MemoryMapError),
    BoardConstruction(Cps3MainCpuBusError),
    Reset(crate::Cps3MainCpuError),
    EmptyStepInstructionBudget,
    StepExecution(String),
    TerminalFault(String),
    /// `run_frame` exhausted its step budget without observing a VBlank rising edge.
    FrameDidNotReachVblank {
        steps: u32,
    },
    /// Research audio mixing failed while publishing a frame.
    AudioRender(Cps3ResearchAudioError),
}

impl fmt::Display for Cps3NoCdResearchSessionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProgramViews(error) => {
                write!(
                    formatter,
                    "CPS-3 no-CD development session media preparation failed: {error}"
                )
            }
            Self::WorkRam(error) => {
                write!(
                    formatter,
                    "CPS-3 no-CD development session work-RAM setup failed: {error}"
                )
            }
            Self::BoardConstruction(error) => {
                write!(
                    formatter,
                    "CPS-3 no-CD development session board construction failed: {error}"
                )
            }
            Self::Reset(error) => {
                write!(
                    formatter,
                    "CPS-3 no-CD development session reset failed: {error}"
                )
            }
            Self::EmptyStepInstructionBudget => formatter
                .write_str("CPS-3 no-CD development step requires a non-zero instruction budget"),
            Self::FrameDidNotReachVblank { steps } => write!(
                formatter,
                "CPS-3 no-CD research frame did not observe VBlank after {steps} development steps"
            ),
            Self::AudioRender(error) => write!(
                formatter,
                "CPS-3 no-CD research audio render failed: {error}"
            ),
            Self::StepExecution(reason) => {
                write!(
                    formatter,
                    "CPS-3 no-CD development session step failed: {reason}"
                )
            }
            Self::TerminalFault(reason) => {
                write!(
                    formatter,
                    "CPS-3 no-CD development session is terminally faulted: {reason}"
                )
            }
        }
    }
}

impl Error for Cps3NoCdResearchSessionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::ProgramViews(error) => Some(error),
            Self::WorkRam(error) => Some(error),
            Self::BoardConstruction(error) => Some(error),
            Self::Reset(error) => Some(error),
            Self::AudioRender(error) => Some(error),
            Self::EmptyStepInstructionBudget
            | Self::StepExecution(_)
            | Self::TerminalFault(_)
            | Self::FrameDidNotReachVblank { .. } => None,
        }
    }
}

/// Owns one isolated, no-CD CPS-3 development session.
#[derive(Clone)]
pub struct Cps3NoCdResearchSession {
    manifest_id: &'static str,
    selected_set_id: &'static str,
    board: Cps3MainCpuBoard,
    reference_clock: Cps3ReferenceBoardClock,
    sprite_preview_renderer: Cps3SpritePreviewRenderer,
    sprite_preview_rendered: bool,
    audio_mixer: Cps3ResearchAudioMixer,
    audio_frame_clock: crate::research_audio::Cps3AudioFrameClock,
    published_stereo: Vec<i16>,
    published_stereo_frames: usize,
    research_frame_published: bool,
    next_step: u64,
    next_frame: u64,
    last_step: Option<u64>,
    last_frame: Option<u64>,
    /// First host-retired instruction count where sprite preview reported opaque_pixels > 0.
    first_opaque_pixels_instructions: Option<u64>,
    /// First host-retired instruction count where sprite preview reported tile_instances_drawn > 0
    /// or tilemap_tiles_drawn > 0.
    first_tiles_drawn_instructions: Option<u64>,
    /// Saturating total of accepted SH-2 maskable interrupts across development steps.
    total_interrupts_accepted: u64,
    /// Observed SH-2 minimum core cycles; excludes externally clocked sleep time.
    total_minimum_core_cycles: u64,
    fault_reason: Option<String>,
}

impl fmt::Debug for Cps3NoCdResearchSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps3NoCdResearchSession")
            .field(
                "contract_id",
                &CPS3_NO_CD_RESEARCH_SESSION_DRIVER_CONTRACT_ID,
            )
            .field("manifest_id", &self.manifest_id)
            .field("selected_set_id", &self.selected_set_id)
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

impl Cps3NoCdResearchSession {
    pub fn new(media: Cps3NoCdResearchBoundMedia) -> Result<Self, Cps3NoCdResearchSessionError> {
        let manifest_id = media.manifest_id();
        let selected_set_id = media.selected_set_id();
        let program_views = media
            .prepare_program_views()
            .map_err(Cps3NoCdResearchSessionError::ProgramViews)?;
        let work_ram = Cps3WritableRam::new(0x0200_0000, 0x0008_0000)
            .map_err(Cps3NoCdResearchSessionError::WorkRam)?;
        let mut board =
            Cps3MainCpuBoard::from_program_views(program_views, work_ram, Sh2Endianness::Big)
                .map_err(Cps3NoCdResearchSessionError::BoardConstruction)?;
        board
            .reset_from_boot_vectors()
            .map_err(Cps3NoCdResearchSessionError::Reset)?;

        Ok(Self::from_prepared_board(
            manifest_id,
            selected_set_id,
            board,
        ))
    }

    fn from_prepared_board(
        manifest_id: &'static str,
        selected_set_id: &'static str,
        board: Cps3MainCpuBoard,
    ) -> Self {
        let mut audio_mixer = Cps3ResearchAudioMixer::new();
        if let Some(sound) = board.sound_state() {
            audio_mixer.sync_cursors_from_sound_state(sound);
        }

        Self {
            manifest_id,
            selected_set_id,
            board,
            reference_clock: Cps3ReferenceBoardClock::new(),
            sprite_preview_renderer: Cps3SpritePreviewRenderer::new(),
            sprite_preview_rendered: false,
            audio_mixer,
            audio_frame_clock: Default::default(),
            published_stereo: vec![0; CPS3_RESEARCH_AUDIO_SAMPLES_PER_FRAME * 2],
            published_stereo_frames: 0,
            research_frame_published: false,
            next_step: 0,
            next_frame: 0,
            last_step: None,
            last_frame: None,
            first_opaque_pixels_instructions: None,
            first_tiles_drawn_instructions: None,
            total_interrupts_accepted: 0,
            total_minimum_core_cycles: 0,
            fault_reason: None,
        }
    }

    /// ROM-free no-CD session that still owns the 128-byte mainboard EEPROM aperture.
    ///
    /// Regions are blank synthetic images, not product flash or copyrighted game ROMs.
    /// Boot-vector reset is not applied: the fixture has no product BIOS vectors.
    pub fn rom_free() -> Result<Self, String> {
        let boot = Cps3ArchiveMember::new("selected", "boot.bin")
            .map_err(|error| format!("ROM-free CPS-3 boot member: {error}"))?;
        let simm = Cps3ArchiveMember::new("selected", "simm1.0")
            .map_err(|error| format!("ROM-free CPS-3 SIMM member: {error}"))?;
        let manifest = Cps3InstalledMediaManifest::preinstalled(
            boot,
            vec![Cps3SimmLaneMember::new(
                Cps3SimmLocation::new(1, 0)
                    .map_err(|error| format!("ROM-free CPS-3 SIMM location: {error}"))?,
                simm,
            )],
        );
        let set = ResolvedArcadeSet {
            selected_set_id: "rom-free-cps3-eeprom-fixture".to_owned(),
            board_id: "capcom_cps3".to_owned(),
            roms: vec![
                ResolvedRom {
                    id: "boot".to_owned(),
                    bytes: vec![0xff; 2],
                    sha256: "rom-free-cps3-eeprom-boot".to_owned(),
                    crc32: 0,
                    source_archive_id: "selected".to_owned(),
                    source_member_path: "boot.bin".to_owned(),
                },
                ResolvedRom {
                    id: "simm".to_owned(),
                    bytes: vec![0x33],
                    sha256: "rom-free-cps3-eeprom-simm".to_owned(),
                    crc32: 0,
                    source_archive_id: "selected".to_owned(),
                    source_member_path: "simm1.0".to_owned(),
                },
            ],
            disks: Vec::new(),
            content_identity_sha256: [0x7a; 32],
        };
        let installed = Cps3InstalledMedia::from_resolved_set(set, &manifest)
            .map_err(|error| format!("ROM-free CPS-3 media: {error}"))?;
        let views = Cps3ProgramViews::from_installed_media(
            installed,
            vec![Cps3RawDataMapping::new(Cps3RawDataSource::BootFlash, 0)],
            vec![Cps3OpcodeImage::from_board_bytes(0, vec![0x00, 0x09]).map_err(|error| {
                format!("ROM-free CPS-3 opcode image: {error}")
            })?],
        )
        .map_err(|error| format!("ROM-free CPS-3 program views: {error}"))?;
        let work_ram = Cps3WritableRam::new(0x0200_0000, 4)
            .map_err(|error| format!("ROM-free CPS-3 work RAM: {error}"))?;
        let board = Cps3MainCpuBoard::from_program_views(views, work_ram, Sh2Endianness::Big)
            .map_err(|error| format!("ROM-free CPS-3 board: {error}"))?;
        if board.eeprom_storage().is_none() {
            return Err("ROM-free CPS-3 fixture must own the EEPROM aperture".to_owned());
        }
        Ok(Self::from_prepared_board(
            "rom-free-cps3-eeprom-fixture",
            "rom-free-cps3-eeprom-fixture",
            board,
        ))
    }

    /// Persistent 128-byte mainboard EEPROM cell image for host NVRAM files.
    ///
    /// The snapshot excludes the volatile read latch. Direct synthetic program
    /// fixtures without a CPS-3 EEPROM aperture return `None`.
    pub fn export_eeprom_nvram(&self) -> Option<Vec<u8>> {
        self.board
            .eeprom_storage()
            .map(|storage| storage.into_bytes().to_vec())
    }

    /// Replaces only the persistent EEPROM backing bytes. Wrong length is
    /// rejected and leaves the live image unchanged.
    pub fn import_eeprom_nvram(&mut self, bytes: &[u8]) -> Result<(), String> {
        let image: [u8; CPS3_EEPROM_STORAGE_BYTE_LEN] = bytes.try_into().map_err(|_| {
            format!(
                "CPS-3 EEPROM image has {} bytes, expected exactly {CPS3_EEPROM_STORAGE_BYTE_LEN}",
                bytes.len()
            )
        })?;
        if !self
            .board
            .replace_eeprom_storage(Cps3EepromStorage::from_bytes(image))
        {
            return Err("CPS-3 EEPROM aperture is unavailable on this session".to_owned());
        }
        Ok(())
    }

    pub const fn capabilities(&self) -> Cps3NoCdResearchSessionCapabilities {
        CPS3_NO_CD_RESEARCH_SESSION_CAPABILITIES
    }

    pub const fn manifest_id(&self) -> &'static str {
        self.manifest_id
    }

    pub const fn selected_set_id(&self) -> &'static str {
        self.selected_set_id
    }

    pub const fn status(&self) -> Cps3NoCdResearchSessionStatus {
        if self.fault_reason.is_some() {
            Cps3NoCdResearchSessionStatus::TerminalFault
        } else if let Some(step) = self.last_step {
            Cps3NoCdResearchSessionStatus::Stepped { step }
        } else {
            Cps3NoCdResearchSessionStatus::Prepared
        }
    }

    pub fn fault_reason(&self) -> Option<&str> {
        self.fault_reason.as_deref()
    }

    /// Runtime A/B switch for the SH-2 block cache (enabled by default); output is identical.
    pub fn set_sh2_block_cache_enabled(&mut self, enabled: bool) {
        self.board.set_sh2_block_cache_enabled(enabled);
    }

    /// Research: flash-backed SIMM lanes (slot, lane, bytes), e.g. to persist a CD install.
    /// CD research: WD33C93 fitted but no drive on the bus (selections time out).
    pub fn attach_scsi_without_drive(&mut self) -> bool {
        self.board.attach_scsi_without_drive()
    }

    pub fn dump_simm_lanes(&self) -> Vec<(u8, u8, Vec<u8>)> {
        self.board.dump_simm_lanes()
    }

    /// CD research: replaces the SCSI trace stop with a WD33C93 + CD-ROM over image.
    pub fn attach_scsi_cd(&mut self, image: crate::scsi_cd::Cps3CdImageHandle) -> bool {
        self.board.attach_scsi_cd(image)
    }

    pub fn scsi_cd(&self) -> Option<&crate::scsi_cd::Cps3Wd33c93> {
        self.board.scsi_cd()
    }

    pub const fn sh2_block_cache_stats(&self) -> lgemu_sh2::Sh2BlockCacheStats {
        self.board.sh2_block_cache_stats()
    }

    pub const fn total_instructions(&self) -> u64 {
        self.board.cpu().instructions_retired()
    }

    pub const fn total_minimum_core_cycles(&self) -> u64 {
        self.total_minimum_core_cycles
    }

    /// Returns a CPU-only checkpoint for diagnosis; it is not a save state.
    pub fn cpu_checkpoint(&self) -> Cps3NoCdResearchSessionCpuCheckpoint {
        let cpu = self.board.cpu();
        Cps3NoCdResearchSessionCpuCheckpoint {
            pc: cpu.pc(),
            pr: cpu.pr(),
            gbr: cpu.gbr(),
            vbr: cpu.vbr(),
            status_register: cpu.status_register(),
            mach: cpu.mach(),
            macl: cpu.macl(),
            registers: *cpu.registers(),
            instructions_retired: cpu.instructions_retired(),
            sleeping: cpu.is_sleeping(),
        }
    }

    /// Borrows PPU state from the most recently stepped board state.
    pub fn ppu_render_view(&self) -> Option<Cps3PpuRenderView<'_>> {
        self.board.ppu_render_view()
    }

    /// Returns retained PPU register/DMA status from the most recently stepped board.
    pub fn ppu_state(&self) -> Option<Cps3PpuState> {
        self.board.ppu_state()
    }

    /// Returns CPS-3 IRQ acknowledge counters from the most recently stepped board.
    pub fn irq_ack_state(&self) -> Option<crate::Cps3IrqAckState> {
        self.board.irq_ack_state()
    }

    /// Returns CPS-3 IRQ source latches from the most recently stepped board.
    pub fn irq_state(&self) -> Option<crate::Cps3IrqState> {
        self.board.irq_state()
    }

    /// Bounded diagnostics for the exact unselected PPU bus gap before character DMA.
    pub fn unselected_ppu_bus_state(&self) -> Option<crate::Cps3UnselectedPpuBusState> {
        self.board.unselected_ppu_bus_state()
    }

    /// Research-only work-RAM byte peek for boot-blocker diagnosis.
    pub fn work_ram_byte(&self, address: u32) -> Result<u8, crate::Cps3BusError> {
        self.board.ram_byte(address)
    }

    /// Research-only: forces the SH-2 PC (clears pending branch/SLEEP); not a save-state edit.
    pub fn force_pc(&mut self, pc: u32) -> Result<(), lgemu_sh2::Sh2ProgramCounterError> {
        self.board.force_cpu_pc(pc)
    }

    /// Research-only host poke into work-RAM for gate / path validation.
    pub fn poke_work_ram_byte(
        &mut self,
        address: u32,
        value: u8,
    ) -> Result<(), crate::Cps3BusError> {
        self.board.poke_ram_byte(address, value)
    }

    /// Research-only host poke (16-bit word) into bus / IO for path validation.
    pub fn poke_cps3_io_u16(
        &mut self,
        address: u32,
        value: u16,
    ) -> Result<(), crate::Cps3BusError> {
        self.board.poke_bus_u16(address, value)
    }

    /// Research-only write watch for the sfiii3n busy-wait work-RAM control block.
    pub fn work_ram_watch_state(&self) -> Option<&crate::Cps3WorkRamWatchState> {
        self.board.work_ram_watch_state()
    }

    /// Saturating total of SH-2 maskable interrupts accepted across all development steps.
    pub const fn total_interrupts_accepted(&self) -> u64 {
        self.total_interrupts_accepted
    }

    /// First retired-instruction count where diagnostic opaque_pixels became non-zero.
    pub const fn first_opaque_pixels_instructions(&self) -> Option<u64> {
        self.first_opaque_pixels_instructions
    }

    /// First retired-instruction count where any tile instance or tilemap tile was drawn.
    pub const fn first_tiles_drawn_instructions(&self) -> Option<u64> {
        self.first_tiles_drawn_instructions
    }

    /// Borrows score-screen state from the most recently stepped board state.
    pub fn score_screen_render_view(&self) -> Option<Cps3ScoreScreenRenderView<'_>> {
        self.board.score_screen_render_view()
    }

    /// Rebuilds the session-owned bounded sprite-only diagnostic preview.
    ///
    /// This consumes the current DMA-latched PPU display list, its explicitly
    /// exposed tilemap source, and retained PPU registers. It intentionally
    /// excludes score-screen foreground data, alpha blending, and palette
    /// effects, so callers must not treat its RGBA bytes as a complete CPS-3
    /// frame.
    pub fn render_sprite_preview(&mut self) -> Option<Cps3SpritePreviewRenderReport> {
        let view = self.board.ppu_render_view()?;
        let report = self.sprite_preview_renderer.render(view);
        self.sprite_preview_rendered = true;
        let retired = self.board.cpu().instructions_retired();
        if report.opaque_pixels > 0 {
            self.first_opaque_pixels_instructions.get_or_insert(retired);
        }
        if report.tile_instances_drawn > 0 || report.tilemap_tiles_drawn > 0 {
            self.first_tiles_drawn_instructions.get_or_insert(retired);
        }
        Some(report)
    }

    /// Borrows the last rendered sprite-only diagnostic RGBA preview.
    ///
    /// `None` means no preview has been rendered for this session. The output
    /// remains valid until the next [`Self::render_sprite_preview`] call.
    pub fn sprite_preview_rgba(&self) -> Option<&[u8]> {
        self.sprite_preview_rendered
            .then_some(self.sprite_preview_renderer.rgba())
    }

    /// Borrows the research framebuffer published by the latest [`Self::run_frame`].
    ///
    /// Research composite: opaque sprite/tilemap preview with Score Screen / FG
    /// overlay (pen 0 transparent). Not a complete CPS-3 PPU composite and not
    /// product video.
    pub fn rgba_framebuffer(&self) -> Option<&[u8]> {
        self.research_frame_published
            .then(|| self.sprite_preview_renderer.rgba())
            .filter(|rgba| rgba.len() == CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES)
    }

    /// Borrows interleaved research stereo PCM (`L,R` i16 pairs) from the latest frame.
    pub fn stereo_audio_i16(&self) -> Option<&[i16]> {
        self.research_frame_published
            .then(|| &self.published_stereo[..self.published_stereo_frames.saturating_mul(2)])
    }

    /// Returns the latest published research frame index, if any.
    pub const fn last_frame(&self) -> Option<u64> {
        self.last_frame
    }

    /// Advances development steps until VBlank, then publishes research RGBA + stereo audio.
    ///
    /// Video is a research composite: opaque sprite/tilemap preview, then Score
    /// Screen / FG overlay. Still not a full CPS-3 PPU composite (no alpha, zoom,
    /// or product board). Audio uses the independent research HLE mixer. Neither
    /// path registers a product board or LINK route.
    pub fn run_frame(
        &mut self,
        input: Cps3CabinetInput,
    ) -> Result<Cps3NoCdResearchSessionFrameSummary, Cps3NoCdResearchSessionError> {
        self.run_frame_with(input, true)
    }

    /// Runs the same frame as [`Self::run_frame`] without composing research video.
    ///
    /// CPU, device, interrupt and audio work (including PCM publication, which advances the
    /// mixer) are identical; only the research framebuffer, its render report and the
    /// first-drawn diagnostics are left as they were. The room image
    /// ([`Self::save_room_state`]) is therefore unaffected by which path ran. Rollback
    /// re-simulation uses this for frames that are never presented.
    pub fn run_frame_without_presentation(
        &mut self,
        input: Cps3CabinetInput,
    ) -> Result<Cps3NoCdResearchSessionFrameSummary, Cps3NoCdResearchSessionError> {
        self.run_frame_with(input, false)
    }

    fn run_frame_with(
        &mut self,
        input: Cps3CabinetInput,
        compose: bool,
    ) -> Result<Cps3NoCdResearchSessionFrameSummary, Cps3NoCdResearchSessionError> {
        if let Some(reason) = self.fault_reason() {
            return Err(Cps3NoCdResearchSessionError::TerminalFault(
                reason.to_owned(),
            ));
        }

        let mut steps = 0_u32;
        let mut last_step = None;
        while steps < CPS3_NO_CD_RESEARCH_FRAME_MAX_STEPS {
            let summary = self.step(input, CPS3_NO_CD_RESEARCH_FRAME_STEP_INSTRUCTION_BUDGET)?;
            steps = steps.saturating_add(1);
            let vblank_risen = summary.vblank_risen;
            last_step = Some(summary);
            if vblank_risen {
                break;
            }
        }
        let Some(last_step) = last_step else {
            return Err(Cps3NoCdResearchSessionError::FrameDidNotReachVblank { steps: 0 });
        };
        if !last_step.vblank_risen {
            return Err(Cps3NoCdResearchSessionError::FrameDidNotReachVblank { steps });
        }

        if !compose {
            if self.board.ppu_render_view().is_none() {
                return Err(self.record_fault(
                    "the constructed no-CD board no longer owns a PPU render view for research video"
                        .to_owned(),
                ));
            }
            return self.finish_frame_audio(steps, last_step, Default::default());
        }

        let sprite_preview = self.render_sprite_preview().ok_or_else(|| {
            self.record_fault(
                "the constructed no-CD board no longer owns a PPU render view for research video"
                    .to_owned(),
            )
        })?;

        // Research SS/FG overlay after sprite/tilemap preview (oracle: FG last).
        // Fail closed: leave the preview unchanged if views or sizes disagree.
        if let (Some(ppu_view), Some(score_view)) = (
            self.board.ppu_render_view(),
            self.board.score_screen_render_view(),
        ) {
            let colour_ram = ppu_view.colour_ram();
            let ss_ram = score_view.ram();
            let score_state = score_view.state();
            let overlay_width = self.sprite_preview_renderer.width();
            let overlay_height = self.sprite_preview_renderer.height();
            let _ = crate::ppu::score_overlay::composite_score_screen_fg(
                self.sprite_preview_renderer.rgba_mut(),
                overlay_width,
                overlay_height,
                crate::ppu::score_overlay::Cps3ScoreScreenOverlayInput::from_score_view(
                    ss_ram,
                    score_state.horizontal_scroll(),
                    score_state.vertical_scroll(),
                    score_state.palette_base(),
                ),
                |colour_index| {
                    let offset = (colour_index as usize).checked_mul(2);
                    let Some(offset) = offset else {
                        return [0, 0, 0, 0xff];
                    };
                    let Some(hi) = colour_ram.get(offset).copied() else {
                        return [0, 0, 0, 0xff];
                    };
                    let Some(lo) = colour_ram.get(offset + 1).copied() else {
                        return [0, 0, 0, 0xff];
                    };
                    // Match renderer::palette_rgb: big-endian 15-bit colour word.
                    let value = u16::from_be_bytes([hi, lo]);
                    let [r, g, b] = crate::ppu::expand_rgb555(value);
                    [r, g, b, 0xff]
                },
            );
        }

        self.finish_frame_audio(steps, last_step, sprite_preview)
    }

    /// Publishes the frame's research PCM (advancing the mixer) and commits the frame index.
    fn finish_frame_audio(
        &mut self,
        steps: u32,
        last_step: Cps3NoCdResearchSessionStepSummary,
        sprite_preview: Cps3SpritePreviewRenderReport,
    ) -> Result<Cps3NoCdResearchSessionFrameSummary, Cps3NoCdResearchSessionError> {
        let sound = self.board.sound_state().ok_or_else(|| {
            self.record_fault(
                "the constructed no-CD board no longer owns CPS-3 sound state for research audio"
                    .to_owned(),
            )
        })?;
        let mut next_audio_clock = self.audio_frame_clock;
        let sample_frames = next_audio_clock.next_frames();
        if self.published_stereo.len() < sample_frames * 2 {
            self.published_stereo.resize(sample_frames * 2, 0);
        }
        {
            let board = &self.board;
            let mut read_sample = |offset: u32| board.read_research_audio_sample_i8(offset);
            self.audio_mixer
                .render_stereo_i16(
                    sound,
                    sample_frames,
                    &mut read_sample,
                    &mut self.published_stereo,
                )
                .map_err(Cps3NoCdResearchSessionError::AudioRender)?;
        }
        self.board
            .store_sound_voice_cursors(self.audio_mixer.voice_cursors());
        self.audio_frame_clock = next_audio_clock;
        self.published_stereo_frames = sample_frames;
        self.research_frame_published = true;

        let frame = self.next_frame;
        self.next_frame = self.next_frame.saturating_add(1);
        self.last_frame = Some(frame);

        Ok(Cps3NoCdResearchSessionFrameSummary {
            frame,
            steps,
            last_step,
            sprite_preview,
            stereo_sample_frames: sample_frames,
        })
    }

    /// Applies cabinet input and executes one bounded, reference-clocked development step.
    ///
    /// This deliberately does not pre-apply a full device frame before a large
    /// CPU budget. Awake CPU work advances PPU and video state only from
    /// retired SH-2 minimum core cycles. A sleeping CPU instead receives one
    /// explicit VBlank wake boundary. It remains a research scheduler, not a
    /// timing-accuracy or playability assertion.
    pub fn step(
        &mut self,
        input: Cps3CabinetInput,
        instruction_budget: u32,
    ) -> Result<Cps3NoCdResearchSessionStepSummary, Cps3NoCdResearchSessionError> {
        if let Some(reason) = self.fault_reason() {
            return Err(Cps3NoCdResearchSessionError::TerminalFault(
                reason.to_owned(),
            ));
        }
        if instruction_budget == 0 {
            return Err(Cps3NoCdResearchSessionError::EmptyStepInstructionBudget);
        }
        if !self.board.set_cabinet_input(input) {
            return Err(self.record_fault(
                "the constructed no-CD board no longer owns its CPS-3 input ports".to_owned(),
            ));
        }

        let (
            execution,
            ppu_timing_available,
            reference_video_timing_available,
            vblank_risen,
            timing,
        ) = if self.board.cpu().is_sleeping() {
            let wake = self
                .board
                .run_research_time_slice(Cps3ResearchTimeSlice {
                    instruction_budget: 1,
                    ppu_elapsed_microseconds: CPS3_NO_CD_RESEARCH_SLEEP_WAKE_PPU_MICROSECONDS,
                    reference_video_ticks: u64::from(CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME),
                })
                .map_err(|error| self.record_fault(error.to_string()))?;
            (
                wake.execution,
                wake.ppu_timing_available,
                wake.reference_video_timing_available,
                wake.vblank_risen,
                Cps3NoCdResearchSessionStepTiming::VblankWakeBoundary {
                    ppu_elapsed_microseconds: CPS3_NO_CD_RESEARCH_SLEEP_WAKE_PPU_MICROSECONDS,
                    reference_video_ticks: u64::from(CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME),
                },
            )
        } else {
            let clocked = self
                .board
                .run_reference_clocked_interval(&mut self.reference_clock, instruction_budget)
                .map_err(|error| self.record_fault(error.to_string()))?;
            (
                clocked.execution,
                clocked.ppu_timing_available,
                clocked.reference_video_timing_available,
                clocked.vblank_risen,
                Cps3NoCdResearchSessionStepTiming::Clocked {
                    minimum_core_cycles_elapsed: clocked.minimum_core_cycles_elapsed,
                    ppu_elapsed_microseconds: clocked.ppu_elapsed_microseconds,
                    reference_video_ticks: clocked.reference_video_ticks,
                },
            )
        };
        if !ppu_timing_available || !reference_video_timing_available {
            return Err(self.record_fault(
                "the constructed no-CD board no longer owns its PPU or reference-video timing state"
                    .to_owned(),
            ));
        }

        self.total_interrupts_accepted = self
            .total_interrupts_accepted
            .saturating_add(u64::from(execution.interrupts_accepted));
        if let Cps3NoCdResearchSessionStepTiming::Clocked {
            minimum_core_cycles_elapsed,
            ..
        } = timing
        {
            self.total_minimum_core_cycles = self
                .total_minimum_core_cycles
                .saturating_add(u64::from(minimum_core_cycles_elapsed));
        }
        let step = self.next_step;
        self.next_step = self.next_step.saturating_add(1);
        self.last_step = Some(step);
        Ok(Cps3NoCdResearchSessionStepSummary {
            step,
            execution,
            ppu_timing_available,
            reference_video_timing_available,
            vblank_risen,
            timing,
        })
    }

    fn record_fault(&mut self, reason: String) -> Cps3NoCdResearchSessionError {
        self.fault_reason = Some(reason.clone());
        Cps3NoCdResearchSessionError::StepExecution(reason)
    }
}

#[cfg(test)]
mod eeprom_nvram_tests;
