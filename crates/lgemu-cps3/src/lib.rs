#![forbid(unsafe_code)]

//! CPS-3 main-CPU and installed-media foundation with an authorized local product path.
//!
//! A host supplies typed program bytes and writable RAM together with their board addresses.
//! [`Cps3InstalledMedia`] adapts an already resolved, explicitly declared Arcade set into
//! path-preserving boot-flash and SIMM-lane bytes. [`Cps3ProgramViews`] retains those raw bytes,
//! exposes a separately prepared CPU program image, and uses it for main-board instruction and
//! operand accesses within matching program-device mappings. [`Cps3SecurityProfile`] derives
//! that image from explicitly selected physical devices. Caller-constructed profiles retain
//! caller-provided key material, while source-owned fixed-set profiles bind reviewed compatibility
//! data only to their declared sets; neither path scans media or falls back to another title. This
//! crate deliberately does not model
//! complete video rendering or sound fidelity, CHD, a SCSI controller, or a general
//! cache array. It does retain register-only sound state, caller-controlled active-low input values
//! and cabinet outputs, a fixed 1 KiB volatile FRAM aperture, score-screen byte-lane
//! RAM/registers, four write-only IRQ acknowledgements with source-latch state, three exact
//! unselected-bus ranges plus one observed no-handler score-screen byte read with bounded
//! diagnostics, and a trace-only WD33C93 aperture. A selected WD33C93 lane records its access and
//! fails rather than
//! supplying a controller, target, or no-media response. An
//! acknowledge clears only its matching source latch; it never asserts another line or clears a
//! source because the CPU accepted it. Before each retired instruction, an explicit CPS-3 board
//! resolves its highest asserted external IRL source. With reset-default ICR.VECMD clear, that
//! bounded resolver uses the SH7604 autovector request; with VECMD set it fails explicitly because
//! this board has no external D7-D0 vector input. Masked-out lanes, reads from those write-only
//! apertures, complete reads from the exact unselected ranges, and the one observed score-screen
//! byte read return the source map's default zero. With an explicit security key, the
//! main-CPU bus additionally owns only the CPS-3 1 KiB executable cache-RAM staging segment:
//! raw guest data and its refreshed opcode view stay separate. The bounded SH7604 behavior makes
//! CCR configuration/purge requests, WTCNT register state, FMR/SBYCR readback state, the bounded
//! BSC register block, the DMAC register file, and the fixed A5 readback window with discarded
//! writes observable. Cached and cache-through external addresses resolve to one physical mapping.
//! The bounded PPU state retains sprite, colour, and character RAM, the boot-visible write groups,
//! explicit no-operation/status reads, sprite-list snapshots, and transactional character/palette
//! DMA from caller-selected raw graphics pairs. Its completion intervals advance only from explicit
//! host board time; a shared character/palette completion latches source IRQ10, while sprite-list
//! completion only clears its busy state. A separate caller-driven reference video profile can
//! latch IRQ12 on a VBlank rising edge; it is independent of PPU DMA time and coalesces multiple
//! crossed edges into the same level latch rather than queuing video events. None of these actions
//! creates a complete renderer, scanline scheduler, measured hardware timing, or a full SH7604 interrupt
//! controller. The BSC state has no bus-timing or
//! refresh-timer effects. The DMAC can
//! finish bounded synchronous memory transfers, but has no asynchronous scheduler or interrupt
//! controller; unsupported transfer targets and interrupt requests remain diagnostic boundaries.
//! Those boundaries stay explicit so installed storage cannot be mistaken for executable CPS-3
//! code.

mod board;
mod cache_ram;
mod cps3_compatibility_security;
mod cps3_eeprom;
mod cps3_scsi_trace;
mod error;
mod graphics_flash;
mod input;
mod integration;
mod io;
mod irq_ack;
mod media;
mod memory;
mod no_cd_profiles;
mod no_cd_research;
mod ppu;
mod ppu_timer_clock;
pub use graphics_flash::Cps3GraphicsFlashError;
mod program_flash;
#[cfg(test)]
pub(crate) use program_flash::CPS3_PROGRAM_FLASH_CHIP_BYTE_LEN;
mod cd_profiles;
#[cfg(test)]
mod program_flash_tests;
#[cfg(test)]
mod program_flash_view_tests;
mod program_views;
mod research_audio;
mod research_manifest;
mod research_session;
mod score_screen;
pub mod scsi_cd;
pub use cd_profiles::{
    CPS3_ERASED_SIMM_LANE_SHA1, CPS3_SIMM_LANE_BYTES, cps3_cd_erased_simm_members,
    cps3_cd_installed_research_board_manifest, sfiii2j_cd_research_board_manifest,
    sfiii3j_cd_research_board_manifest, sfiiij_cd_research_board_manifest,
};
mod security;
mod sh7604;
mod sound;
mod state;
mod video_timing;
pub use state::{CPS3_MAX_STATE_BYTES, CPS3_ROOM_STATE_SCHEMA_VERSION, Cps3StateError};

pub use board::{
    Cps3ExecutionInterval, Cps3MainCpuBoard, Cps3PpuTimerClockedExecutionInterval,
    Cps3ReferenceClockedExecutionInterval, Cps3ResearchTimeSlice, Cps3ResearchTimeSliceResult,
};
pub use cache_ram::{CPS3_CACHE_RAM_BASE_ADDRESS, CPS3_CACHE_RAM_BYTE_LEN};
pub use cps3_eeprom::{
    CPS3_EEPROM_BASE_ADDRESS, CPS3_EEPROM_END_EXCLUSIVE_ADDRESS, CPS3_EEPROM_STORAGE_BYTE_LEN,
    Cps3EepromStorage,
};
pub use cps3_scsi_trace::{
    CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS, CPS3_SCSI_WD33C93_INDIRECT_END_EXCLUSIVE_ADDRESS,
    Cps3ScsiTraceAccess, Cps3ScsiTraceDirection, Cps3ScsiTracePort, Cps3ScsiTraceState,
};
pub use error::{Cps3BusError, Cps3DmacTransferBoundary, Cps3MainCpuError, Cps3MemoryMapError};
pub use input::{Cps3CabinetButtons, Cps3CabinetInput, Cps3InputPorts};
pub use integration::{
    CPS3_CORE_EVIDENCE_ASSESSMENTS, CPS3_CORE_EVIDENCE_CONTRACT_ID, CPS3_REQUIRED_PRODUCT_GATES,
    Cps3CoreEvidenceAssessment, Cps3CoreEvidenceBlocker, Cps3CoreEvidenceGate,
    Cps3CoreEvidenceStatus, Cps3IntegrationGate, Cps3ProductStatus, cps3_product_status,
};
pub use io::{
    CPS3_DEV_DIPSW_BASE_ADDRESS, CPS3_DEV_DIPSW_END_EXCLUSIVE_ADDRESS, CPS3_EXTRA_INPUTS_ADDRESS,
    CPS3_EXTRA_INPUTS_END_EXCLUSIVE_ADDRESS, CPS3_INPUTS_ADDRESS,
    CPS3_INPUTS_END_EXCLUSIVE_ADDRESS, CPS3_OUTPORT_ADDRESS, CPS3_OUTPORT_END_EXCLUSIVE_ADDRESS,
    Cps3IoState,
};
pub use irq_ack::{
    CPS3_IRQ_ACK_BYTE_LEN, CPS3_IRQ6_ACK_ADDRESS, CPS3_IRQ10_ACK_ADDRESS, CPS3_IRQ12_ACK_ADDRESS,
    CPS3_IRQ14_ACK_ADDRESS, Cps3IrqAckLine, Cps3IrqAckState, Cps3IrqState,
};
pub use media::{
    Cps3ArchiveMember, Cps3InstallMode, Cps3InstalledMedia, Cps3InstalledMediaError,
    Cps3InstalledMediaManifest, Cps3InstalledMediaMember, Cps3SimmLaneMember, Cps3SimmLocation,
    Cps3SimmSlot,
};
pub use memory::{Cps3MemoryRegion, Cps3ProgramImage, Cps3WritableRam};
pub use no_cd_profiles::{
    CPS3_REDEARTHN_BOOT_FLASH_BYTE_LEN, CPS3_REDEARTHN_BOOT_FLASH_MEMBER_PATH,
    CPS3_REDEARTHN_PROGRAM_SIMM_BYTE_LEN, CPS3_REDEARTHN_RESEARCH_ARCHIVE_FILE_NAME,
    CPS3_REDEARTHN_RESEARCH_ARCHIVE_ID, CPS3_REDEARTHN_RESEARCH_MANIFEST_ID,
    CPS3_REDEARTHN_RESEARCH_MANIFEST_REVISION, CPS3_REDEARTHN_RESEARCH_SET_ID,
    CPS3_REDEARTHN_SIMM_LANE_BYTE_LEN, CPS3_SFIII3N_BOOT_FLASH_BYTE_LEN,
    CPS3_SFIII3N_BOOT_FLASH_MEMBER_PATH, CPS3_SFIII3N_PROGRAM_SIMM_BYTE_LEN,
    CPS3_SFIII3N_RESEARCH_ARCHIVE_FILE_NAME, CPS3_SFIII3N_RESEARCH_ARCHIVE_ID,
    CPS3_SFIII3N_RESEARCH_MANIFEST_ID, CPS3_SFIII3N_RESEARCH_MANIFEST_REVISION,
    CPS3_SFIII3N_RESEARCH_SET_ID, CPS3_SFIII3N_SIMM_LANE_BYTE_LEN,
    jojobanr1_research_board_manifest, jojobanr1_security_profile, jojon_research_board_manifest,
    jojon_security_profile, redearthn_research_board_manifest, redearthn_security_profile,
    sfiii2n_research_board_manifest, sfiii2n_security_profile, sfiii3n_research_board_manifest,
    sfiii3n_security_profile, sfiiin_research_board_manifest, sfiiin_security_profile,
};
pub use no_cd_research::{
    Cps3NoCdResearchBoardManifest, Cps3NoCdResearchBoundMedia, Cps3NoCdResearchError,
};
pub use ppu::{
    CPS3_CHARACTER_RAM_BYTE_LEN, CPS3_CHARACTER_RAM_WINDOW_BASE_ADDRESS,
    CPS3_CHARACTER_RAM_WINDOW_END_EXCLUSIVE_ADDRESS, CPS3_COLOUR_RAM_BASE_ADDRESS,
    CPS3_COLOUR_RAM_END_EXCLUSIVE_ADDRESS, CPS3_PPU_CHARACTER_DMA_ADDRESS,
    CPS3_PPU_CHARACTER_DMA_COMPLETION_MICROSECONDS, CPS3_PPU_CHARACTER_DMA_END_EXCLUSIVE_ADDRESS,
    CPS3_PPU_CHARACTER_PALETTE_DMA_COMPLETION_MICROSECONDS, CPS3_PPU_CHARACTER_RAM_BANK_ADDRESS,
    CPS3_PPU_CHARACTER_RAM_BANK_END_EXCLUSIVE_ADDRESS, CPS3_PPU_DMA_STATUS_ADDRESS,
    CPS3_PPU_DMA_STATUS_END_EXCLUSIVE_ADDRESS, CPS3_PPU_GRAPHICS_FLASH_BANK_ADDRESS,
    CPS3_PPU_GRAPHICS_FLASH_BANK_END_EXCLUSIVE_ADDRESS, CPS3_PPU_PALETTE_DMA_ADDRESS,
    CPS3_PPU_PALETTE_DMA_COMPLETION_MICROSECONDS, CPS3_PPU_PALETTE_DMA_END_EXCLUSIVE_ADDRESS,
    CPS3_PPU_REGISTER_BASE_ADDRESS, CPS3_PPU_REGISTER_END_EXCLUSIVE_ADDRESS,
    CPS3_PPU_SPRITE_LIST_DMA_COMPLETION_MICROSECONDS, CPS3_PPU_SPRITE_LIST_DMA_CONTROL_ADDRESS,
    CPS3_PPU_SPRITE_LIST_DMA_CONTROL_END_EXCLUSIVE_ADDRESS, CPS3_SPRITE_PREVIEW_FRAME_HEIGHT,
    CPS3_SPRITE_PREVIEW_FRAME_RGBA_BYTES, CPS3_SPRITE_PREVIEW_FRAME_WIDTH,
    CPS3_SPRITE_PREVIEW_MAX_PIXEL_SAMPLES, CPS3_SPRITE_PREVIEW_MAX_TILE_INSTANCES,
    CPS3_SPRITE_RAM_BASE_ADDRESS, CPS3_SPRITE_RAM_END_EXCLUSIVE_ADDRESS, Cps3PpuError,
    Cps3PpuRenderView, Cps3PpuState, Cps3SpritePreviewRenderReport, Cps3SpritePreviewRenderer,
};
pub use ppu_timer_clock::{
    CPS3_REFERENCE_MAIN_CPU_CORE_CYCLES_PER_PPU_MICROSECOND,
    CPS3_REFERENCE_MAIN_CPU_INTERNAL_CORE_HZ, Cps3PpuTimerClock, Cps3ReferenceBoardClock,
    Cps3ReferenceBoardClockAdvance,
};
pub use program_views::{
    CPS3_FRAM_BASE_ADDRESS, CPS3_FRAM_BYTE_LEN, CPS3_FRAM_END_EXCLUSIVE_ADDRESS,
    CPS3_GRAPHICS_FLASH_BASE_ADDRESS, CPS3_GRAPHICS_FLASH_END_EXCLUSIVE_ADDRESS,
    CPS3_SCORE_SCREEN_OBSERVED_UNSELECTED_READ_ADDRESS, CPS3_UNSELECTED_0515_BUS_BASE_ADDRESS,
    CPS3_UNSELECTED_0515_BUS_END_EXCLUSIVE_ADDRESS, CPS3_UNSELECTED_IO_BUS_BASE_ADDRESS,
    CPS3_UNSELECTED_IO_BUS_END_EXCLUSIVE_ADDRESS, CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS,
    CPS3_UNSELECTED_PPU_BUS_END_EXCLUSIVE_ADDRESS, CPS3_WORK_RAM_WATCH_BASE_ADDRESS,
    CPS3_WORK_RAM_WATCH_END_EXCLUSIVE_ADDRESS, CPS3_WORK_RAM_WATCH_FLAG_ADDRESS,
    CPS3_WORK_RAM_WATCH_PROGRESS_ADDRESS, CPS3_WORK_RAM_WATCH_R14_BASE_ADDRESS,
    CPS3_WORK_RAM_WATCH_R14_END_EXCLUSIVE_ADDRESS, CPS3_WORK_RAM_WATCH_R14_PROGRESS_ADDRESS,
    Cps3BootRomWriteAccess, Cps3BootRomWriteState, Cps3BusAccessWidth, Cps3GraphicsSimmPairMapping,
    Cps3MainCpuBus, Cps3MainCpuBusError, Cps3OpcodeImage, Cps3ProgramViews, Cps3ProgramViewsError,
    Cps3RawDataMapping, Cps3RawDataSource, Cps3UnmappedBusAccess, Cps3UnmappedBusAccessDirection,
    Cps3UnselectedIoBusAccess, Cps3UnselectedIoBusState, Cps3UnselectedPpuBusAccess,
    Cps3UnselectedPpuBusState, Cps3WorkRamWatchSource, Cps3WorkRamWatchState,
    Cps3WorkRamWatchWrite,
};
pub use research_audio::{
    CPS3_REFERENCE_FRAME_RATE_DENOMINATOR, CPS3_REFERENCE_FRAME_RATE_NUMERATOR,
    CPS3_RESEARCH_AUDIO_CLOCK_DIVISOR, CPS3_RESEARCH_AUDIO_OUTPUT_CLOCK_HZ,
    CPS3_RESEARCH_AUDIO_SAMPLE_BASE_BIAS, CPS3_RESEARCH_AUDIO_SAMPLE_RATE,
    CPS3_RESEARCH_AUDIO_SAMPLES_PER_FRAME, Cps3ResearchAudioError, Cps3ResearchAudioMixer,
    Cps3ResearchAudioVoiceCursor,
};
pub use research_manifest::{
    CPS3_RESEARCH_BOARD_ID, Cps3ExplicitResearchManifest, Cps3ExplicitResearchManifestError,
    Cps3ResearchMediaBinding, Cps3ResearchMediaBindingError,
};
pub use research_session::{
    CPS3_NO_CD_RESEARCH_FRAME_MAX_STEPS, CPS3_NO_CD_RESEARCH_FRAME_STEP_INSTRUCTION_BUDGET,
    CPS3_NO_CD_RESEARCH_SESSION_CAPABILITIES, CPS3_NO_CD_RESEARCH_SESSION_DRIVER_CONTRACT_ID,
    Cps3NoCdResearchSession, Cps3NoCdResearchSessionCapabilities,
    Cps3NoCdResearchSessionCapabilityStatus, Cps3NoCdResearchSessionCpuCheckpoint,
    Cps3NoCdResearchSessionError, Cps3NoCdResearchSessionFrameSummary,
    Cps3NoCdResearchSessionStatus, Cps3NoCdResearchSessionStepSummary,
    Cps3NoCdResearchSessionStepTiming,
};
pub use score_screen::{
    CPS3_SCORE_SCREEN_RAM_BASE_ADDRESS, CPS3_SCORE_SCREEN_RAM_BYTE_LEN,
    CPS3_SCORE_SCREEN_RAM_END_EXCLUSIVE_ADDRESS, CPS3_SCORE_SCREEN_REGISTER_BASE_ADDRESS,
    CPS3_SCORE_SCREEN_REGISTER_END_EXCLUSIVE_ADDRESS, Cps3ScoreScreenRenderView,
    Cps3ScoreScreenState, Cps3UnknownScoreScreenRegisterWrite,
};
pub use security::{
    CPS3_BOOT_FLASH_BASE_ADDRESS, CPS3_BOOT_FLASH_PHYSICAL_APERTURE_BYTES, CPS3_SIMM1_BASE_ADDRESS,
    CPS3_SIMM2_BASE_ADDRESS, Cps3SecurityDevice, Cps3SecurityError, Cps3SecurityKey,
    Cps3SecurityProfile, Cps3SecurityRange, Cps3SecuritySimmRange, Cps3SecurityTransform,
};
pub use sh7604::{
    CPS3_SH7604_A5_WINDOW_BASE_ADDRESS, CPS3_SH7604_A5_WINDOW_END_EXCLUSIVE_ADDRESS,
    CPS3_SH7604_BCR1_ADDRESS, CPS3_SH7604_BCR2_ADDRESS, CPS3_SH7604_BSC_END_EXCLUSIVE_ADDRESS,
    CPS3_SH7604_BSC_REGISTER_WIDTH_BYTES, CPS3_SH7604_CCR_ADDRESS, CPS3_SH7604_CCR_WIDTH_BYTES,
    CPS3_SH7604_DMAC_ADDRESS_MASK, CPS3_SH7604_DMAC_CHANNEL_COUNT, CPS3_SH7604_DMAC_CHCR0_ADDRESS,
    CPS3_SH7604_DMAC_CHCR1_ADDRESS, CPS3_SH7604_DMAC_DAR0_ADDRESS, CPS3_SH7604_DMAC_DAR1_ADDRESS,
    CPS3_SH7604_DMAC_DMAOR_ADDRESS, CPS3_SH7604_DMAC_DRCR0_ADDRESS, CPS3_SH7604_DMAC_DRCR1_ADDRESS,
    CPS3_SH7604_DMAC_MAX_SYNCHRONOUS_TRANSFER_BYTES, CPS3_SH7604_DMAC_REGISTER_WIDTH_BYTES,
    CPS3_SH7604_DMAC_SAR0_ADDRESS, CPS3_SH7604_DMAC_SAR1_ADDRESS, CPS3_SH7604_DMAC_TCR0_ADDRESS,
    CPS3_SH7604_DMAC_TCR1_ADDRESS, CPS3_SH7604_DMAC_VCRDMA0_ADDRESS,
    CPS3_SH7604_DMAC_VCRDMA1_ADDRESS, CPS3_SH7604_DMAC_ZERO_TCR_TRANSFER_COUNT,
    CPS3_SH7604_EXTERNAL_ADDRESS_MASK, CPS3_SH7604_FMR_SBYCR_ADDRESS,
    CPS3_SH7604_FMR_SBYCR_WIDTH_BYTES, CPS3_SH7604_FRT_END_EXCLUSIVE_ADDRESS,
    CPS3_SH7604_FRT_FICR_ADDRESS, CPS3_SH7604_FRT_FRC_ADDRESS, CPS3_SH7604_FRT_FTCSR_ADDRESS,
    CPS3_SH7604_FRT_OCR_ADDRESS, CPS3_SH7604_FRT_TCR_ADDRESS, CPS3_SH7604_FRT_TIER_ADDRESS,
    CPS3_SH7604_FRT_TOCR_ADDRESS, CPS3_SH7604_INTC_ICR_ADDRESS, CPS3_SH7604_INTC_ICR_WIDTH_BYTES,
    CPS3_SH7604_INTC_IPRB_ADDRESS, CPS3_SH7604_INTC_IPRB_VCR_END_EXCLUSIVE_ADDRESS,
    CPS3_SH7604_INTC_VCRA_ADDRESS, CPS3_SH7604_INTC_VCRB_ADDRESS, CPS3_SH7604_INTC_VCRC_ADDRESS,
    CPS3_SH7604_INTC_VCRD_ADDRESS, CPS3_SH7604_MCR_ADDRESS, CPS3_SH7604_RTCNT_ADDRESS,
    CPS3_SH7604_RTCOR_ADDRESS, CPS3_SH7604_RTCSR_ADDRESS, CPS3_SH7604_WCR_ADDRESS,
    CPS3_SH7604_WTCNT_ADDRESS, CPS3_SH7604_WTCNT_WIDTH_BYTES, Cps3Sh7604BscState,
    Cps3Sh7604CcrState, Cps3Sh7604DmacChannelState, Cps3Sh7604DmacState, Cps3Sh7604FmrSbycrState,
    Cps3Sh7604FrtState, Cps3Sh7604IntcState, Cps3Sh7604WtcntState,
};
pub use sound::{
    CPS3_SOUND_BASE_ADDRESS, CPS3_SOUND_END_EXCLUSIVE_ADDRESS, CPS3_SOUND_KEY_ADDRESS,
    CPS3_SOUND_KEY_END_EXCLUSIVE_ADDRESS, CPS3_SOUND_VOICE_COUNT, CPS3_SOUND_VOICE_REGISTER_COUNT,
    Cps3SoundAccessWidth, Cps3SoundState, Cps3SoundVoiceState, Cps3UnknownSoundAccess,
};
pub use video_timing::{
    CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME, CPS3_REFERENCE_VIDEO_VBLANK_START_TICK,
    Cps3ReferenceVideoTimingState,
};
