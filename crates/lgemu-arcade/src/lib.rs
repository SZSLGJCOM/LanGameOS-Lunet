//! Lunet arcade facade for local board implementations.
//!
//! `ArcadeMachine` accepts registered board-specific media contracts and owns
//! their local runtime dispatch. LGARC M68K v1 and CPS-1 retain separate
//! cartridge, timing, input, output, and state implementations behind this
//! facade. No generic MAME-set or unregistered-board compatibility is claimed.

use std::path::Path;

pub mod audio;
mod board_adapter;
pub mod cartridge;
mod collection_probe;
pub mod console;
#[cfg(test)]
mod frame_bench;
pub mod input;
mod local_firmware;
pub mod machine;
pub mod memory;
mod playability_evidence;
mod startup_evidence;

// Development targets only. No archive routing or Android launch until
// execution with real media has been verified.

pub use audio::{
    AUDIO_CHANNELS, AUDIO_FRAMES_PER_VIDEO_FRAME, AUDIO_SAMPLE_RATE, AUDIO_VOICE_COUNT,
};
pub use board_adapter::CPS1_QSOUND_AUDIO_SPEC;
pub use cartridge::{ArcadeCartridge, LGARC_MAX_ARCHIVE_BYTES};
pub const CPS1_MAX_ARCHIVE_BYTES: u64 = lgemu_cps::MAX_ROM_ARCHIVE_BYTES;
pub use collection_probe::{
    RegisteredArchiveMetadataMatch, inspect_registered_zip_metadata,
    inspect_registered_zip_metadata_reader,
};
pub use console::{ArcadeConsole, ArcadeFrameSummary, FRAME_BUFFER_LEN};
pub use input::{ArcadeFrameInput, ArcadePad};
pub use lgemu_arcade_contract::{
    ARCADE_BOARD_DESCRIPTORS, ARCADE_CATALOG, ArcadeAudioSpec, ArcadeBoardAdmission,
    ArcadeBoardDescriptor, ArcadeBoardId, ArcadeCatalogAvailability, ArcadeCatalogBoardRef,
    ArcadeCatalogEntry, ArcadeDisplayRotation, ArcadeInputSpec, ArcadeMediaFormat,
    ArcadeTimingSpec, ArcadeVideoSpec, LGARC_FORMAT_VERSION_V1, LGARC_HEADER_SIZE,
    LGARC_M68K_V1_DESCRIPTOR, LGARC_MAX_IMAGE_BYTES, LgarcFormatError, LgarcHeader,
    arcade_catalog_entry, board_descriptor, product_board_descriptor,
};
pub use lgemu_arcade_contract::{ARCADE_HELD_BOARD_DESCRIPTORS, IGS_PGM_DESCRIPTOR};
pub use lgemu_cps::{
    Cps1DevelopmentAssessment, Cps1DevelopmentAssessmentError, Cps1DevelopmentAssessmentErrorKind,
    Cps1DevelopmentEvidence, Cps1DevelopmentStatus, Cps1LaunchSupportError,
    cps1_development_assessment, cps1_development_assessments, require_cps1_development_status,
    require_cps1_local_launch_support,
};
pub use local_firmware::ArcadeLocalFirmware;
pub use machine::{
    ArcadeCabinetButtons, ArcadeCabinetFrameInput, ArcadeMachine, ArcadeMachineFrameSummary,
    ArcadeMedia,
};
pub use memory::{FRAME_HEIGHT, FRAME_WIDTH};
pub use playability_evidence::{
    SF2_PLAYABILITY_MAX_FRAMES, Sf2PlayabilityEvidence, verify_sf2_playability_diagnostic_from_zip,
    verify_sf2_playability_evidence,
};
pub use startup_evidence::{
    CPS1_STARTUP_EVIDENCE_FRAMES, Cps1StartupEvidence, verify_cps1_startup_diagnostic_from_zip,
    verify_cps1_startup_evidence, verify_cps1_startup_evidence_with_checkpoint,
};

/// Returns the registered set identity suggested by an Arcade ZIP filename.
///
/// This is a cheap scheduling hint for large user libraries. It never admits
/// media: import and launch paths must still parse the complete archive and
/// verify every registered ROM digest through [`ArcadeMedia`].
pub fn registered_archive_set_id(path: &Path) -> Option<&'static str> {
    let is_zip = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"));
    if !is_zip {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    lgemu_cps::romdb::layout_by_id(stem).map(|layout| layout.id)
}

/// Enumerates the authoritative CPS-1 filename hints for bounded archive-worker requests.
/// Returned names do not grant media admission; the complete payload still requires its loader.
pub fn registered_cps1_set_ids() -> impl Iterator<Item = &'static str> {
    lgemu_cps::romdb::registered_layouts()
        .iter()
        .map(|layout| layout.id)
}

/// Returns the player-facing title declared for one registered CPS-1 layout.
///
/// The layout ID remains the stable media and launch binding. This facade keeps
/// presentation consumers outside the CPS ROM database while preventing them
/// from turning set IDs such as `sf2` into player-visible game names.
pub fn cps1_title_for_layout(layout_id: &str) -> Option<&'static str> {
    lgemu_cps::romdb::layout_by_id(layout_id).map(|layout| layout.title)
}

/// Returns the layout-owned presentation orientation declared by a registered
/// CPS-1 set. `None` means that `layout_id` is not a compiled CPS-1 layout;
/// `Some(ArcadeDisplayRotation::None)` is a registered landscape layout.
///
/// Callers use this before creating a runtime output binding, so the raw board
/// framebuffer and its static video descriptor remain unchanged.
pub fn cps1_display_rotation_for_layout(layout_id: &str) -> Option<ArcadeDisplayRotation> {
    let rotation = lgemu_cps::romdb::layout_by_id(layout_id)?
        .runtime_profile
        .display_rotation;
    Some(match rotation {
        lgemu_cps::romdb::CpsDisplayRotation::None => ArcadeDisplayRotation::None,
        lgemu_cps::romdb::CpsDisplayRotation::CounterClockwise90 => {
            ArcadeDisplayRotation::CounterClockwise90
        }
    })
}

fn arcade_rotation_from_mame_degrees(degrees: u16) -> ArcadeDisplayRotation {
    ArcadeDisplayRotation::from_mame_rotation_degrees(degrees)
        .unwrap_or(ArcadeDisplayRotation::None)
}

/// Returns the presentation orientation declared by a CPS-2 set id.
///
/// Unknown or not-yet-catalogued identifiers follow [`lgemu_cps2::Cps2Rotation`]:
/// they present as [`ArcadeDisplayRotation::None`] rather than as a missing
/// layout. The raw 384x224 framebuffer is unchanged.
pub fn cps2_display_rotation_for_set(set_id: &str) -> ArcadeDisplayRotation {
    arcade_rotation_from_mame_degrees(lgemu_cps2::Cps2Rotation::for_set_id(set_id).mame_degrees())
}

/// Returns the presentation orientation declared by a System 16 / 16A / 16B /
/// 16C or System 18 layout id, including clone prefixes recognized by
/// [`lgemu_system16::System16Rotation::for_layout`].
///
/// Unknown identifiers present as [`ArcadeDisplayRotation::None`]. The raw
/// 320x224 framebuffer is unchanged.
pub fn system16_display_rotation_for_layout(layout_id: &str) -> ArcadeDisplayRotation {
    arcade_rotation_from_mame_degrees(
        lgemu_system16::System16Rotation::for_layout(layout_id).mame_degrees(),
    )
}

/// Presented size of a registered board's native framebuffer after `rotation`.
pub fn arcade_presented_size(board: ArcadeBoardId, rotation: ArcadeDisplayRotation) -> (u16, u16) {
    let video = board_descriptor(board).video;
    rotation.presented_size(video.width, video.height)
}

/// Returns the matched canonical CPS-1 parent layout for a group of fully verified layout IDs.
///
/// This is an admission-selection helper, not a media verifier: callers must first use the
/// strict CPS-1 archive inspection APIs and pass only every layout that inspection validated.
/// The result is `None` when a clone's parent is absent, an ID is unknown, or the group spans
/// unrelated parent lineages.
pub fn canonical_cps1_root_for_verified_layout_ids(layout_ids: &[&str]) -> Option<&'static str> {
    let layouts = layout_ids
        .iter()
        .map(|layout_id| lgemu_cps::romdb::layout_by_id(layout_id))
        .collect::<Option<Vec<_>>>()?;
    lgemu_cps::romdb::canonical_root_layout_for_verified_layouts(&layouts).map(|layout| layout.id)
}

/// Build a valid LGARC M68K v1 AV fixture.
///
/// The guest writes one RGBA pixel and configures the deterministic PSG before
/// entering a 68000 `BRA.S .` loop (`60 FE`).
pub fn build_synthetic_arcade_rom() -> Vec<u8> {
    let program = [
        0x20, 0x7c, 0x00, 0x80, 0x00, 0x00, // movea.l #VIDEO_RAM_BASE,a0
        0x20, 0x3c, 0x20, 0x18, 0x38, 0xff, // move.l #rgba,d0
        0x20, 0xc0, // move.l d0,(a0)+
        0x22, 0x7c, 0x00, 0xa0, 0x00, 0x20, // movea.l #AUDIO_BASE,a1
        0x32, 0xfc, 0x01, 0x00, // move.w #frequency,(a1)+
        0x32, 0xfc, 0x01, 0x80, // move.w #enabled|volume,(a1)+
        0x32, 0xfc, 0xff, 0xff, // move.w #full-stereo-pan,(a1)+
        0x60, 0xfe, // bra.s .
    ];
    LgarcHeader::build_m68k_v1_image("SYNTH ARCADE", 0x0000_0100, 0, &program)
        .expect("the built-in LGARC fixture is valid")
}

#[cfg(test)]
mod tests;
