//! CPS-2 candidate-media foundation for LanGame Arcade.
//!
//! This crate accepts an explicitly manifested, bounded ZIP snapshot, assembles reviewed board
//! regions, binds physical media to an approved executable identity, and provides bounded 68000
//! and Z80 research probes. It includes narrowly attributed encrypted-opcode preparation,
//! qndream and mvsc research-frame rendering, and an explicit-caller-firmware path that connects
//! the Z80 front end to QSound HLE output in caller-owned slices. No runtime audio sink or product
//! launch route is admitted.

#![forbid(unsafe_code)]

mod admission;
mod audio_cpu;
mod bus;
mod cipher;
mod eeprom;
mod executable;
mod input;
mod integration;
mod local_archive_profile;
mod main_audio_probe;
mod main_cpu;
mod media;
mod media_rotation;
mod physical_profile;
mod profile;
mod qsound;
mod qsound_firmware_load;
mod raster;
mod regions;
mod research_manifest;
mod research_session;
mod runtime;
mod single_set;
mod timing;
pub mod video;

use emulator_research_boundary::ZeroCapabilityPolicy;
use lgemu_arcade_contract::{ArcadeBoardId, board_descriptor};

pub use admission::{
    CPS2_EXECUTION_ADMISSION_CONTRACT_ID, Cps2ContentAdmissionBlockReason,
    Cps2ContentAdmissionState, Cps2ContentArtifactKind, Cps2ExecutionAdmissionState,
    assess_content_admission, assess_execution_admission,
};
pub use audio_cpu::{
    CPS2_AUDIO_CPU_CHECKPOINT_CONTRACT_ID, CPS2_AUDIO_CPU_EXECUTION_PROBE_CONTRACT_ID,
    CPS2_AUDIO_CPU_EXECUTION_PROBE_OUTPUT_LABEL, CPS2_AUDIO_CPU_HZ, CPS2_AUDIO_CPU_IRQ_HZ,
    CPS2_AUDIO_CPU_MAX_STEPS_PER_FRAME, CPS2_AUDIO_CPU_MAX_T_STATES_PER_FRAME,
    CPS2_AUDIO_CPU_T_STATES_PER_FRAME, CPS2_QSOUND_MAX_SAMPLE_FRAMES_PER_VIDEO_FRAME,
    CPS2_QSOUND_STEREO_CHANNELS, Cps2AudioCpuCheckpoint, Cps2AudioCpuExecutionProbe,
    Cps2AudioCpuExecutionProbeSummary, Cps2AudioCpuProbeLifecycle, Cps2AudioCpuQSoundRamWrite,
    Cps2QSoundFramePlan, Cps2QSoundRegisterWrite, Cps2QSoundStereoSample,
};
pub use bus::{
    Cps2BusAccessDiagnostics, Cps2InputPorts, Cps2ResearchExceptionVectorTargetFacts,
    Cps2ResearchExceptionVectorViewFacts, Cps2ResearchInstructionFetchTargetFacts,
    Cps2UnmappedBusAccess,
};
pub use cipher::{CPS2_BSD3_FEISTEL_CIPHER_REVISION, Cps2EncryptedOpcodeRange};
pub use eeprom::CPS2_EEPROM_NVRAM_BYTES;
#[cfg(test)]
pub use executable::CPS2_PLAINTEXT_FIXTURE_IMPLEMENTATION_REVISION;
pub use executable::{
    CPS2_EXECUTABLE_MEDIA_CONTRACT_ID, Cps2ExecutableMedia, Cps2OpcodeKey, Cps2OpcodeKeyError,
    Cps2OpcodePreparation, Cps2OpcodePreparationError, Cps2PhysicalMedia,
};
pub use input::{
    Cps2ExecutionProbeInput, Cps2ExecutionProbePlayerInput, Cps2ExtraPlayersInput, Cps2InputLayout,
};
pub use integration::{
    CPS2_CORE_EVIDENCE_ASSESSMENTS, CPS2_CORE_EVIDENCE_CONTRACT_ID, CPS2_REQUIRED_PRODUCT_GATES,
    Cps2CoreEvidenceAssessment, Cps2CoreEvidenceBlocker, Cps2CoreEvidenceGate,
    Cps2CoreEvidenceStatus, Cps2IntegrationGate, Cps2ProductStatus, cps2_product_status,
};
pub use local_archive_profile::{
    CPS2_LOCAL_ARCHIVE_PROFILE_CONTRACT_ID, Cps2LocalArchiveProfileError,
    local_archive_research_board_manifest,
};
pub use main_audio_probe::{
    CPS2_MAIN_AUDIO_EXECUTION_PROBE_CONTRACT_ID, CPS2_ROOM_STATE_SCHEMA_VERSION,
    CPS2_STATE_MAX_BYTES, CPS2_STATE_SCHEMA_VERSION, Cps2MainAudioExecutionProbe,
    Cps2MainAudioExecutionProbeSummary,
};
pub use media::{
    CPS2_KEY_BYTES, CPS2_MAX_ARCHIVE_BYTES, CPS2_MEDIA_CONTRACT_ID, Cps2ContentIdentity,
    Cps2ContentManifest, Cps2Media, Cps2MediaError,
};
pub use media_rotation::Cps2Rotation;
pub use physical_profile::{
    Cps2PhysicalRomLoad, Cps2PhysicalRomMember, Cps2PhysicalSetProfile,
    armwar_physical_set_profile, armwaru_physical_set_profile, avsp_physical_set_profile,
    avspj_physical_set_profile, avspu_physical_set_profile, batcir_physical_set_profile,
    batcira_physical_set_profile, batcirj_physical_set_profile, choko_physical_set_profile,
    csclub_physical_set_profile, cybots_physical_set_profile, ddsom_physical_set_profile,
    ddtod_physical_set_profile, ddtodj_physical_set_profile, ddtodu_physical_set_profile,
    dimahoo_physical_set_profile, dimahoou_physical_set_profile, dstlk_physical_set_profile,
    dstlka_physical_set_profile, dstlku_physical_set_profile, ecofghtr_physical_set_profile,
    ecofghtru_physical_set_profile, gigawing_physical_set_profile, gigawingh_physical_set_profile,
    hsf2_physical_set_profile, hsf2a_physical_set_profile, jyangoku_physical_set_profile,
    megaman2_physical_set_profile, mmancp2u_physical_set_profile, mmatrix_physical_set_profile,
    mmatrixj_physical_set_profile, mpang_physical_set_profile, msh_physical_set_profile,
    mshvsf_physical_set_profile, mshvsfa_physical_set_profile, mshvsfu_physical_set_profile,
    mvsc_physical_set_profile, mvscu_physical_set_profile,
    nineteen_forty_four_j_physical_set_profile, nineteen_forty_four_physical_set_profile,
    nineteen_forty_four_u_physical_set_profile, nineteen_xx_physical_set_profile,
    nwarr_physical_set_profile, pfghtj_physical_set_profile, progeara_physical_set_profile,
    pzloop2_physical_set_profile, qndream_physical_set_profile, ringdest_physical_set_profile,
    ringdesta_physical_set_profile, ringdesth_physical_set_profile, sfa_physical_set_profile,
    sfa2_physical_set_profile, sfa3_physical_set_profile, sfa3u_physical_set_profile,
    sfz2al_physical_set_profile, sgemf_physical_set_profile, sgemfa_physical_set_profile,
    spf2t_physical_set_profile, ssf2_physical_set_profile, ssf2t_physical_set_profile,
    ssf2ta_physical_set_profile, ssf2tu_physical_set_profile, vhunt2_physical_set_profile,
    vsav_physical_set_profile, vsav2_physical_set_profile, vsava_physical_set_profile,
    vsavu_physical_set_profile, xmcota_physical_set_profile, xmcotau_physical_set_profile,
    xmvsf_physical_set_profile, xmvsfa_physical_set_profile,
};
pub use profile::{
    CPS2_APPROVED_SET_PROFILE_CONTRACT_ID, Cps2ApprovedSetProfile, Cps2BoardRevision,
    Cps2InputCapabilities, Cps2RequiredRegion, Cps2RequiredRegions,
};
pub use qsound::state::Cps2QSoundHleState;
pub use qsound::{
    CPS2_QSOUND_DSP_DUMP_BYTES, CPS2_QSOUND_DSP_REGION_BYTES, CPS2_QSOUND_DSP_WORDS,
    CPS2_QSOUND_OUTPUT_CLOCK_DIVISOR, CPS2_QSOUND_OUTPUT_CLOCK_HZ, Cps2QSoundDspFirmware,
    Cps2QSoundFirmwareError, Cps2QSoundHle, Cps2QSoundMode, Cps2QSoundProgram,
};
pub use qsound_firmware_load::{
    Cps2QSoundFirmwareLoadError, QSOUND_DEVICE_MEMBER_NAME, QSOUND_DEVICE_REGION_CRC32,
    QSOUND_DEVICE_ZIP_NAME, load_qsound_firmware_from_path, load_qsound_firmware_from_rom_root,
    qsound_firmware_candidates_beside, resolve_qsound_firmware_beside_rom_root,
};
pub use regions::{
    CPS2_MAIN_CPU_VIEW_CONTRACT_ID, CPS2_MAX_AUDIO_CPU_BYTES, CPS2_MAX_GRAPHICS_BYTES,
    CPS2_MAX_LOADS_PER_MEMBER, CPS2_MAX_MAIN_CPU_BYTES, CPS2_MAX_MANIFEST_MEMBERS,
    CPS2_MAX_QSOUND_SAMPLE_BYTES, CPS2_REGION_CONTRACT_ID, Cps2BoardMedia, Cps2LoadTransform,
    Cps2ProgramProtection, Cps2Region, Cps2RegionCoverage, Cps2RegionManifest, Cps2RegionRange,
    Cps2RegionSizes, Cps2RomLoad, Cps2RomMember,
};
pub use research_manifest::{
    CPS2_RESEARCH_BOARD_MANIFEST_CONTRACT_ID, CPS2_RESEARCH_EXECUTION_LEASE_CONTRACT_ID,
    Cps2ResearchBoardManifest, Cps2ResearchBoundMedia, Cps2ResearchExecutionLease,
    Cps2ResearchManifestError, armwar_research_board_manifest, armwaru_research_board_manifest,
    avsp_research_board_manifest, avspj_research_board_manifest, avspu_research_board_manifest,
    batcir_research_board_manifest, batcira_research_board_manifest,
    batcirj_research_board_manifest, choko_research_board_manifest, csclub_research_board_manifest,
    cybots_research_board_manifest, ddsom_research_board_manifest, ddtod_research_board_manifest,
    ddtodj_research_board_manifest, ddtodu_research_board_manifest,
    dimahoo_research_board_manifest, dimahoou_research_board_manifest,
    dstlk_research_board_manifest, dstlka_research_board_manifest, dstlku_research_board_manifest,
    ecofghtr_research_board_manifest, ecofghtru_research_board_manifest,
    gigawing_research_board_manifest, gigawingh_research_board_manifest,
    hsf2_research_board_manifest, hsf2a_research_board_manifest, jyangoku_research_board_manifest,
    megaman2_research_board_manifest, mmancp2u_research_board_manifest,
    mmatrix_research_board_manifest, mmatrixj_research_board_manifest,
    mpang_research_board_manifest, msh_research_board_manifest, mshvsf_research_board_manifest,
    mshvsfa_research_board_manifest, mshvsfu_research_board_manifest, mvsc_research_board_manifest,
    mvscu_research_board_manifest, nineteen_forty_four_j_research_board_manifest,
    nineteen_forty_four_research_board_manifest, nineteen_forty_four_u_research_board_manifest,
    nineteen_xx_research_board_manifest, nwarr_research_board_manifest,
    pfghtj_research_board_manifest, progeara_research_board_manifest,
    pzloop2_research_board_manifest, qndream_research_board_manifest,
    ringdest_research_board_manifest, ringdesta_research_board_manifest,
    ringdesth_research_board_manifest, sfa_research_board_manifest, sfa2_research_board_manifest,
    sfa3_research_board_manifest, sfa3u_research_board_manifest, sfz2al_research_board_manifest,
    sgemf_research_board_manifest, sgemfa_research_board_manifest, spf2t_research_board_manifest,
    ssf2_research_board_manifest, ssf2t_research_board_manifest, ssf2ta_research_board_manifest,
    ssf2tu_research_board_manifest, vhunt2_research_board_manifest, vsav_research_board_manifest,
    vsav2_research_board_manifest, vsava_research_board_manifest, vsavu_research_board_manifest,
    xmcota_research_board_manifest, xmcotau_research_board_manifest, xmvsf_research_board_manifest,
    xmvsfa_research_board_manifest,
};
pub use research_session::{
    CPS2_RESEARCH_SESSION_CAPABILITIES, CPS2_RESEARCH_SESSION_DRIVER_CONTRACT_ID,
    CPS2_RESEARCH_SESSION_PUBLICATION_LABEL, Cps2ResearchSessionCapabilities,
    Cps2ResearchSessionCapabilityStatus, Cps2ResearchSessionDriver, Cps2ResearchSessionError,
    Cps2ResearchSessionFrameSummary, Cps2ResearchSessionPublishedFrame, Cps2ResearchSessionStatus,
};
pub use runtime::{
    CPS2_EXECUTION_PROBE_CHECKPOINT_CONTRACT_ID, CPS2_EXECUTION_PROBE_CONTRACT_ID,
    CPS2_EXECUTION_PROBE_HEIGHT, CPS2_EXECUTION_PROBE_MAX_CYCLES_PER_FRAME,
    CPS2_EXECUTION_PROBE_MAX_INSTRUCTIONS_PER_FRAME, CPS2_EXECUTION_PROBE_OUTPUT_LABEL,
    CPS2_EXECUTION_PROBE_RGBA_BYTES, CPS2_EXECUTION_PROBE_WIDTH, CPS2_MAIN_CPU_CYCLES_PER_FRAME,
    CPS2_MAIN_CPU_HZ, CPS2_RESEARCH_GUEST_FRAMEBUFFER_OUTPUT_LABEL, Cps2ExecutionProbe,
    Cps2ExecutionProbeCheckpoint, Cps2ExecutionProbeLifecycle, Cps2ExecutionProbeOutput,
    Cps2ExecutionProbeSummary, Cps2FramePresentation,
};
pub use single_set::infer_unmerged_region_manifest;

pub const CPS2_RESEARCH_PLATFORM_ID: &str = "capcom_cps2";
pub const CPS2_PRODUCT_BOARD_ID: ArcadeBoardId = ArcadeBoardId::CapcomCps2;
#[deprecated(note = "CPS-2 is product-registered; use CPS2_PRODUCT_BOARD_ID")]
pub const CPS2_RESEARCH_BOARD_ID: ArcadeBoardId = CPS2_PRODUCT_BOARD_ID;

pub const fn product_board_descriptor() -> &'static lgemu_arcade_contract::ArcadeBoardDescriptor {
    board_descriptor(CPS2_PRODUCT_BOARD_ID)
}

#[deprecated(note = "CPS-2 is product-registered; use product_board_descriptor")]
pub const fn research_board_descriptor() -> &'static lgemu_arcade_contract::ArcadeBoardDescriptor {
    product_board_descriptor()
}

pub const fn host_policy() -> ZeroCapabilityPolicy {
    ZeroCapabilityPolicy
}
