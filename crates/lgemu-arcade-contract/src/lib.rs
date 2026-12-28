//! Media formats, cabinet controls and timing for arcade boards.
//!
//! Historical identifiers are readable even when a board has no runtime.
//! Use the product catalog when choosing a game to launch.

mod catalog;
mod research;

pub use catalog::{
    ARCADE_CATALOG, ArcadeCatalogAvailability, ArcadeCatalogBoardRef, ArcadeCatalogEntry,
    arcade_catalog_entry,
};
pub use research::{
    ARCADE_RESEARCH_BOARD_DESCRIPTORS, ARCADE_RESEARCH_CATALOG, ArcadeResearchBoardDescriptor,
    ArcadeResearchBoardFamilyId, ArcadeResearchBoardId, ArcadeResearchBoardStatus,
    ArcadeResearchCatalogEntry, ArcadeResearchDeviceStage, ArcadeResearchEvidenceStatus,
    ArcadeResearchMediaDependency, ArcadeResearchMediaDependencyKind,
    ArcadeResearchMediaDependencyRequirement, ArcadeResearchMediaIdentityDescriptor,
    ArcadeResearchMediaIdentityKind, ArcadeResearchProductLaunchGate, ArcadeResearchStageEvidence,
    CAVE_RESEARCH_CATALOG_ENTRY, CAVE_RESEARCH_DESCRIPTOR, KONAMI_TMNT_RESEARCH_CATALOG_ENTRY,
    KONAMI_TMNT_RESEARCH_DESCRIPTOR, TAITO_F3_RESEARCH_CATALOG_ENTRY, TAITO_F3_RESEARCH_DESCRIPTOR,
    TOAPLAN2_RESEARCH_CATALOG_ENTRY, TOAPLAN2_RESEARCH_DESCRIPTOR,
    arcade_research_board_descriptor, arcade_research_catalog_entry,
    arcade_research_media_dependencies,
};

use std::fmt;

pub const LGARC_MAGIC: [u8; 5] = *b"LGARC";
pub const LGARC_HEADER_SIZE: usize = 0x40;
pub const LGARC_FORMAT_VERSION_V1: u8 = 1;
pub const LGARC_MAX_IMAGE_BYTES: u64 = 256 * 1024 + LGARC_HEADER_SIZE as u64;

const FORMAT_VERSION_OFFSET: usize = 0x05;
const RESERVED_HEADER_START: usize = 0x06;
const RESERVED_HEADER_END: usize = 0x08;
const GAME_TITLE_RANGE: std::ops::Range<usize> = 0x08..0x18;
const BOARD_ID_RANGE: std::ops::Range<usize> = 0x18..0x28;
const PROGRAM_OFFSET_FIELD: usize = 0x28;
const ENTRY_POINT_FIELD: usize = 0x2C;
const LOAD_ADDRESS_FIELD: usize = 0x30;
const PROGRAM_SIZE_FIELD: usize = 0x34;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArcadeBoardId {
    LgarcM68kV1,
    CapcomCps1,
    CapcomCps2,
    CapcomCps3,
    SnkNeoGeoMvs,
    SegaSystem16,
    /// Sega System 18 has a distinct media and timing contract.
    SegaSystem18,
    /// Sega X Board (MAME segaxbd.cpp).
    SegaXBoard,
    /// IGS PolyGame Master. Recognized for metadata and save identification.
    IgsPgm,
    Cave,
    Toaplan2,
    KonamiTmnt,
    TaitoF3,
    NamcoPacman,
    ToaplanSnowBros,
    VideoSystemAeroFighters,
    Psikyo68020,
    KonamiContra,
    Capcom1943,
    TechnosDoubleDragon,
    TaitoBubbleBobble,
    SeibuRaiden,
    NamcoSystem12,
    IremM92,
}

impl ArcadeBoardId {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LgarcM68kV1 => "lgarc_m68k_v1",
            Self::CapcomCps1 => "capcom_cps1",
            Self::CapcomCps2 => "capcom_cps2",
            Self::CapcomCps3 => "capcom_cps3",
            Self::SnkNeoGeoMvs => "snk_neogeo_mvs",
            Self::SegaSystem16 => "sega_system16",
            Self::SegaSystem18 => "sega_system18",
            Self::SegaXBoard => "sega_xboard",
            Self::IgsPgm => "igs_pgm",
            Self::Cave => "cave_68000",
            Self::Toaplan2 => "toaplan_gp9001",
            Self::KonamiTmnt => "konami_68000",
            Self::TaitoF3 => "taito_f3_68020",
            Self::NamcoPacman => "namco_pacman",
            Self::ToaplanSnowBros => "toaplan_snowbros",
            Self::VideoSystemAeroFighters => "vsystem_aerofgt",
            Self::Psikyo68020 => "psikyo_68020",
            Self::KonamiContra => "konami_contra",
            Self::Capcom1943 => "capcom_1943",
            Self::TechnosDoubleDragon => "technos_ddragon",
            Self::TaitoBubbleBobble => "taito_bublbobl",
            Self::SeibuRaiden => "seibu_raiden",
            Self::NamcoSystem12 => "namco_system12",
            Self::IremM92 => "irem_m92",
        }
    }

    pub fn parse(value: &str) -> Result<Self, LgarcFormatError> {
        match value {
            "lgarc_m68k_v1" => Ok(Self::LgarcM68kV1),
            "capcom_cps1" => Ok(Self::CapcomCps1),
            "capcom_cps2" => Ok(Self::CapcomCps2),
            "capcom_cps3" => Ok(Self::CapcomCps3),
            "snk_neogeo_mvs" => Ok(Self::SnkNeoGeoMvs),
            "sega_system16" => Ok(Self::SegaSystem16),
            "sega_system18" => Ok(Self::SegaSystem18),
            "sega_xboard" => Ok(Self::SegaXBoard),
            "igs_pgm" => Ok(Self::IgsPgm),
            "cave_68000" => Ok(Self::Cave),
            "toaplan_gp9001" => Ok(Self::Toaplan2),
            "konami_68000" => Ok(Self::KonamiTmnt),
            "taito_f3_68020" => Ok(Self::TaitoF3),
            "namco_pacman" => Ok(Self::NamcoPacman),
            "toaplan_snowbros" => Ok(Self::ToaplanSnowBros),
            "vsystem_aerofgt" => Ok(Self::VideoSystemAeroFighters),
            "psikyo_68020" => Ok(Self::Psikyo68020),
            "konami_contra" => Ok(Self::KonamiContra),
            "capcom_1943" => Ok(Self::Capcom1943),
            "technos_ddragon" => Ok(Self::TechnosDoubleDragon),
            "taito_bublbobl" => Ok(Self::TaitoBubbleBobble),
            "seibu_raiden" => Ok(Self::SeibuRaiden),
            "namco_system12" => Ok(Self::NamcoSystem12),
            "irem_m92" => Ok(Self::IremM92),
            _ => Err(LgarcFormatError::new(format!(
                "unsupported Arcade board '{value}'"
            ))),
        }
    }

    /// Backward-compatible board identity decoder for stored records.
    pub fn parse_historical(value: &str) -> Result<Self, LgarcFormatError> {
        Self::parse(value)
    }
}

impl fmt::Display for ArcadeBoardId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeVideoSpec {
    pub width: u16,
    pub height: u16,
    pub bytes_per_pixel: u8,
}

/// Board-native frame cadence used by deterministic diagnostics and capture.
///
/// This deliberately remains separate from [`ArcadeVideoSpec`]. Pixel geometry
/// does not determine emulation time, and consumers must not borrow a timing
/// constant from another console family when sampling an Arcade board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeTimingSpec {
    /// Whole frames represented by `frame_rate_denominator` seconds.
    pub frame_rate_numerator: u32,
    /// Positive duration corresponding to `frame_rate_numerator` frames.
    pub frame_rate_denominator: u32,
}

/// Layout-owned presentation orientation for a board-native framebuffer.
///
/// This is intentionally independent from [`ArcadeVideoSpec`]: the latter
/// describes the stable raw framebuffer contract exposed by a board, while a
/// registered game layout may ask a presenter to rotate that image. Keeping
/// the two separate prevents a vertical CPS title from changing the native
/// dimensions for every game sharing the same board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArcadeDisplayRotation {
    None,
    CounterClockwise90,
    Clockwise90,
}

impl ArcadeDisplayRotation {
    /// MAME GAME-line orientation in degrees: `ROT0` upright, `ROT90` turns
    /// the native image clockwise, `ROT270` counter-clockwise. Other values
    /// (`ROT180`, flips) have no presenter rotation here.
    pub const fn from_mame_rotation_degrees(degrees: u16) -> Option<Self> {
        match degrees {
            0 => Some(Self::None),
            90 => Some(Self::Clockwise90),
            270 => Some(Self::CounterClockwise90),
            _ => None,
        }
    }

    /// Presented width and height after applying this rotation to a
    /// board-native framebuffer. Vertical cabinets swap the axes; the
    /// framebuffer itself is unchanged.
    pub const fn presented_size(self, native_width: u16, native_height: u16) -> (u16, u16) {
        match self {
            Self::None => (native_width, native_height),
            Self::Clockwise90 | Self::CounterClockwise90 => (native_height, native_width),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeAudioSpec {
    pub sample_rate: u32,
    pub channels: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeInputSpec {
    pub local_player_count: u8,
    pub action_button_count: u8,
    pub coin_slots: u8,
    pub has_start_buttons: bool,
    pub has_service_button: bool,
    pub has_dip_switches: bool,
}

/// The media contract used to select a board before creating a machine.
///
/// This is deliberately board-specific. A generic Arcade label is not a media
/// format and must never trigger extension-only loading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArcadeMediaFormat {
    LgarcV1,
    /// CPS-1 multi-chip archive with a board-specific verified layout.
    Cps1Archive,
    /// CPS-2 multi-chip archive with a board-specific verified layout.
    Cps2Archive,
    /// CPS-3 no-cd / SIMM archive with a board-specific verified layout.
    Cps3Archive,
    /// Neo Geo MVS cartridge archive with a board-specific verified layout.
    NeoGeoMvsArchive,
    SegaSystem16Archive,
    /// System 18 multi-chip archive (MAME segas18.cpp set layouts).
    SegaSystem18Archive,
    /// X Board multi-chip archive (MAME segaxbd.cpp set layouts).
    SegaXBoardArchive,
    IgsPgmArchive,
    CaveArchive,
    Toaplan2Archive,
    KonamiTmntArchive,
    TaitoF3Archive,
    NamcoPacmanArchive,
    ToaplanSnowBrosArchive,
    VideoSystemAeroFightersArchive,
    Psikyo68020Archive,
    KonamiContraArchive,
    Capcom1943Archive,
    TechnosDoubleDragonArchive,
    TaitoBubbleBobbleArchive,
    SeibuRaidenArchive,
    NamcoSystem12Archive,
    IremM92Archive,
}

/// Whether a board has a registered runtime/media descriptor. This does not authorize
/// ordinary import, local launch or LINK; those are checked at their product entry points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArcadeBoardAdmission {
    RuntimeRegistered,
    QuarantinedPendingIndependentProvenanceReview,
    /// Identity and media contract are fixed, but no board runtime exists yet;
    /// the board is not a product board and has no import or launch route.
    HeldPendingRuntimeImplementation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeBoardDescriptor {
    pub id: ArcadeBoardId,
    pub display_name: &'static str,
    pub admission: ArcadeBoardAdmission,
    /// A bounded guest program-memory map when the board owns a single program
    /// image. Multi-chip boards describe their media through `media_format`.
    pub program_memory_limit_bytes: Option<u32>,
    pub media_format: ArcadeMediaFormat,
    pub video: ArcadeVideoSpec,
    pub timing: ArcadeTimingSpec,
    pub audio: ArcadeAudioSpec,
    pub input: ArcadeInputSpec,
}

pub const LGARC_M68K_V1_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::LgarcM68kV1,
    display_name: "LanGame Arcade M68K v1",
    admission: ArcadeBoardAdmission::RuntimeRegistered,
    program_memory_limit_bytes: Some(256 * 1024),
    media_format: ArcadeMediaFormat::LgarcV1,
    video: ArcadeVideoSpec {
        width: 320,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 60,
        frame_rate_denominator: 1,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 2,
    },
    input: ArcadeInputSpec {
        local_player_count: 2,
        action_button_count: 4,
        coin_slots: 2,
        has_start_buttons: true,
        has_service_button: false,
        has_dip_switches: true,
    },
};

/// Registered CPS-1 board descriptor. Its archive contract is deliberately separate from
/// LGARC, so callers cannot route an arbitrary Arcade ZIP by extension alone.
pub const CAPCOM_CPS1_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::CapcomCps1,
    display_name: "Capcom CPS-1",
    admission: ArcadeBoardAdmission::RuntimeRegistered,
    program_memory_limit_bytes: None,
    media_format: ArcadeMediaFormat::Cps1Archive,
    video: ArcadeVideoSpec {
        width: 384,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        // 8 MHz / 512 pixels per scanline, with 262 scanlines per frame.
        frame_rate_numerator: 15_625,
        frame_rate_denominator: 262,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 1,
    },
    input: ArcadeInputSpec {
        local_player_count: 2,
        action_button_count: 6,
        coin_slots: 2,
        has_start_buttons: true,
        has_service_button: false,
        has_dip_switches: true,
    },
};

/// Registered CPS-2 board descriptor. Archive contract is separate from CPS-1/LGARC.
pub const CAPCOM_CPS2_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::CapcomCps2,
    display_name: "Capcom CPS-2",
    admission: ArcadeBoardAdmission::RuntimeRegistered,
    program_memory_limit_bytes: None,
    media_format: ArcadeMediaFormat::Cps2Archive,
    video: ArcadeVideoSpec {
        width: 384,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 15_625,
        frame_rate_denominator: 262,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 24_038,
        channels: 2,
    },
    input: ArcadeInputSpec {
        local_player_count: 2,
        action_button_count: 6,
        coin_slots: 2,
        has_start_buttons: true,
        has_service_button: false,
        has_dip_switches: false,
    },
};

/// Registered CPS-3 board descriptor. Media completeness is still enforced at load time.
pub const CAPCOM_CPS3_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::CapcomCps3,
    display_name: "Capcom CPS-3",
    admission: ArcadeBoardAdmission::RuntimeRegistered,
    program_memory_limit_bytes: None,
    media_format: ArcadeMediaFormat::Cps3Archive,
    video: ArcadeVideoSpec {
        width: 384,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        // MAME capcom/cps3.cpp: XTAL(42'954'545) / 5 pixel clock, 546 x 264 raw screen.
        frame_rate_numerator: 8_590_909,
        frame_rate_denominator: 144_144,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 37_286,
        channels: 2,
    },
    input: ArcadeInputSpec {
        local_player_count: 2,
        action_button_count: 6,
        coin_slots: 2,
        has_start_buttons: true,
        has_service_button: false,
        has_dip_switches: false,
    },
};

/// Registered Neo Geo MVS board descriptor.
pub const SNK_NEO_GEO_MVS_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::SnkNeoGeoMvs,
    display_name: "SNK Neo Geo MVS",
    admission: ArcadeBoardAdmission::RuntimeRegistered,
    program_memory_limit_bytes: None,
    media_format: ArcadeMediaFormat::NeoGeoMvsArchive,
    video: ArcadeVideoSpec {
        width: 320,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 15_625,
        frame_rate_denominator: 264,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 2,
    },
    input: ArcadeInputSpec {
        local_player_count: 2,
        action_button_count: 4,
        coin_slots: 2,
        has_start_buttons: true,
        has_service_button: false,
        has_dip_switches: false,
    },
};

pub const SEGA_SYSTEM16_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::SegaSystem16,
    display_name: "Sega System 16",
    admission: ArcadeBoardAdmission::RuntimeRegistered,
    program_memory_limit_bytes: None,
    media_format: ArcadeMediaFormat::SegaSystem16Archive,
    video: ArcadeVideoSpec {
        width: 320,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 60,
        frame_rate_denominator: 1,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 1,
    },
    input: ArcadeInputSpec {
        local_player_count: 2,
        action_button_count: 3,
        coin_slots: 2,
        has_start_buttons: true,
        has_service_button: false,
        has_dip_switches: false,
    },
};

/// IGS PGM: 20 MHz MC68000, 448x224 from a 640x264 raster at a 10 MHz pixel
/// clock (59.185 Hz), ICS2115 synth resampled to 44.1 kHz on one speaker,
/// two pairs of players with four buttons and one coin input per player.
/// A game can use a smaller panel. The BIOS can also come from pgm.zip.
///
/// Retained for archive identification. No PGM runtime is registered.
pub const IGS_PGM_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::IgsPgm,
    display_name: "IGS PolyGame Master",
    admission: ArcadeBoardAdmission::QuarantinedPendingIndependentProvenanceReview,
    program_memory_limit_bytes: None,
    media_format: ArcadeMediaFormat::IgsPgmArchive,
    video: ArcadeVideoSpec {
        width: 448,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        // 20 MHz / (1280 CPU cycles per line * 264 lines).
        frame_rate_numerator: 20_000_000,
        frame_rate_denominator: 337_920,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 1,
    },
    input: ArcadeInputSpec {
        local_player_count: 4,
        action_button_count: 4,
        coin_slots: 4,
        has_start_buttons: true,
        has_service_button: true,
        has_dip_switches: true,
    },
};

// Preserve older save identifiers without exposing unimplemented boards in the library.
const MISSING_RUNTIME: ArcadeBoardAdmission =
    ArcadeBoardAdmission::HeldPendingRuntimeImplementation;

pub const CAVE_68K_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::Cave,
    display_name: "CAVE 68000",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::CaveArchive,
    video: ArcadeVideoSpec {
        height: 240,
        ..SEGA_SYSTEM16_DESCRIPTOR.video
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 31_250,
        frame_rate_denominator: 543,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 2,
    },
    input: ArcadeInputSpec {
        action_button_count: 3,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const TOAPLAN_GP9001_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::Toaplan2,
    display_name: "Toaplan 2",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::Toaplan2Archive,
    video: ArcadeVideoSpec {
        height: 240,
        ..SEGA_SYSTEM16_DESCRIPTOR.video
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 15_625,
        frame_rate_denominator: 262,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 2,
    },
    input: ArcadeInputSpec {
        action_button_count: 3,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const KONAMI_68K_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::KonamiTmnt,
    display_name: "Konami TMNT",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::KonamiTmntArchive,
    video: ArcadeVideoSpec {
        height: 224,
        ..SEGA_SYSTEM16_DESCRIPTOR.video
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 15_625,
        frame_rate_denominator: 264,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 2,
    },
    input: ArcadeInputSpec {
        action_button_count: 3,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const TAITO_F3_020_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::TaitoF3,
    display_name: "Taito F3",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::TaitoF3Archive,
    video: ArcadeVideoSpec {
        height: 232,
        ..SEGA_SYSTEM16_DESCRIPTOR.video
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 26_686_000,
        frame_rate_denominator: 452_736,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 2,
    },
    input: ArcadeInputSpec {
        action_button_count: 6,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const NAMCO_PACMAN_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::NamcoPacman,
    display_name: "Namco Pac-Man",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::NamcoPacmanArchive,
    video: ArcadeVideoSpec {
        width: 288,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 2_000,
        frame_rate_denominator: 33,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 48_000,
        channels: 2,
    },
    input: ArcadeInputSpec {
        action_button_count: 0,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const TOAPLAN_SNOWBROS_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::ToaplanSnowBros,
    display_name: "Toaplan Snow Bros.",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::ToaplanSnowBrosArchive,
    video: ArcadeVideoSpec {
        width: 256,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 115,
        frame_rate_denominator: 2,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 1,
    },
    input: ArcadeInputSpec {
        action_button_count: 2,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const VIDEO_SYSTEM_AERO_FIGHTERS_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::VideoSystemAeroFighters,
    display_name: "Video System Aero Fighters",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::VideoSystemAeroFightersArchive,
    video: ArcadeVideoSpec {
        width: 320,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 6_131,
        frame_rate_denominator: 100,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 2,
    },
    input: ArcadeInputSpec {
        action_button_count: 2,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const PSIKYO_68020_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::Psikyo68020,
    display_name: "Psikyo 68020",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::Psikyo68020Archive,
    video: ArcadeVideoSpec {
        width: 320,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 3_579_545,
        frame_rate_denominator: 59_736,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 2,
    },
    input: ArcadeInputSpec {
        action_button_count: 3,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const KONAMI_CONTRA_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::KonamiContra,
    display_name: "Konami Contra",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::KonamiContraArchive,
    video: ArcadeVideoSpec {
        width: 280,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 15_625,
        frame_rate_denominator: 264,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 2,
    },
    input: ArcadeInputSpec {
        action_button_count: 2,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const CAPCOM_1943_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::Capcom1943,
    display_name: "Capcom 1943",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::Capcom1943Archive,
    video: ArcadeVideoSpec {
        width: 256,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 15_625,
        frame_rate_denominator: 262,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 48_000,
        channels: 1,
    },
    input: ArcadeInputSpec {
        action_button_count: 2,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const TECHNOS_DOUBLE_DRAGON_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::TechnosDoubleDragon,
    display_name: "Technos Double Dragon",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::TechnosDoubleDragonArchive,
    video: ArcadeVideoSpec {
        width: 256,
        height: 240,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 15_625,
        frame_rate_denominator: 272,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 1,
    },
    input: ArcadeInputSpec {
        action_button_count: 3,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const TAITO_BUBBLE_BOBBLE_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::TaitoBubbleBobble,
    display_name: "Taito Bubble Bobble",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::TaitoBubbleBobbleArchive,
    video: ArcadeVideoSpec {
        width: 256,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 15_625,
        frame_rate_denominator: 264,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 2,
    },
    input: ArcadeInputSpec {
        action_button_count: 2,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const SEIBU_RAIDEN_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::SeibuRaiden,
    display_name: "Seibu Raiden",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::SeibuRaidenArchive,
    video: ArcadeVideoSpec {
        width: 256,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 298,
        frame_rate_denominator: 5,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 48_000,
        channels: 2,
    },
    input: ArcadeInputSpec {
        action_button_count: 2,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const NAMCO_SYSTEM12_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::NamcoSystem12,
    display_name: "Namco System 12",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::NamcoSystem12Archive,
    video: ArcadeVideoSpec {
        width: 512,
        height: 240,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 60,
        frame_rate_denominator: 1,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 48_000,
        channels: 2,
    },
    input: ArcadeInputSpec {
        action_button_count: 4,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

pub const IREM_M92_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::IremM92,
    display_name: "Irem M92",
    admission: MISSING_RUNTIME,
    media_format: ArcadeMediaFormat::IremM92Archive,
    video: ArcadeVideoSpec {
        width: 320,
        height: 240,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 3_333_333,
        frame_rate_denominator: 55_544,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 48_000,
        channels: 2,
    },
    input: ArcadeInputSpec {
        action_button_count: 2,
        ..SEGA_SYSTEM16_DESCRIPTOR.input
    },
    program_memory_limit_bytes: None,
};

/// Boards that are wired end to end but not admitted to the product. They
/// are not in [`ARCADE_BOARD_DESCRIPTORS`] and have no product archive route.
pub const ARCADE_HELD_BOARD_DESCRIPTORS: &[ArcadeBoardDescriptor] = &[IGS_PGM_DESCRIPTOR];

/// Product identities whose board runtime does not exist yet. Unlike
/// [ARCADE_HELD_BOARD_DESCRIPTORS] they are not wired end to end; they are
/// catalogued as HeldPendingRuntimeImplementation and never offered to run.
pub const ARCADE_RUNTIME_PENDING_BOARD_DESCRIPTORS: &[ArcadeBoardDescriptor] = &[
    SEGA_SYSTEM18_DESCRIPTOR,
    CAVE_68K_DESCRIPTOR,
    TOAPLAN_GP9001_DESCRIPTOR,
    KONAMI_68K_DESCRIPTOR,
    TAITO_F3_020_DESCRIPTOR,
    NAMCO_PACMAN_DESCRIPTOR,
    TOAPLAN_SNOWBROS_DESCRIPTOR,
    VIDEO_SYSTEM_AERO_FIGHTERS_DESCRIPTOR,
    PSIKYO_68020_DESCRIPTOR,
    KONAMI_CONTRA_DESCRIPTOR,
    CAPCOM_1943_DESCRIPTOR,
    TECHNOS_DOUBLE_DRAGON_DESCRIPTOR,
    TAITO_BUBBLE_BOBBLE_DESCRIPTOR,
    SEIBU_RAIDEN_DESCRIPTOR,
    NAMCO_SYSTEM12_DESCRIPTOR,
    IREM_M92_DESCRIPTOR,
    SEGA_XBOARD_DESCRIPTOR,
];

/// Sega System 18 (segas18.cpp:1364-1430): 10 MHz 68000, 315-5313 VDP over the
/// System 16B layers, 320x224 at 57.23 Hz (verified on PCB, :1403), two
/// YM3438 + RF5C68 on one mono speaker (:1419-1430).
pub const SEGA_SYSTEM18_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::SegaSystem18,
    display_name: "Sega System 18",
    admission: MISSING_RUNTIME,
    program_memory_limit_bytes: None,
    media_format: ArcadeMediaFormat::SegaSystem18Archive,
    video: ArcadeVideoSpec {
        width: 320,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 5_723,
        frame_rate_denominator: 100,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 1,
    },
    input: ArcadeInputSpec {
        local_player_count: 2,
        action_button_count: 3,
        coin_slots: 2,
        has_start_buttons: true,
        has_service_button: false,
        has_dip_switches: false,
    },
};

/// Sega X Board (segaxbd.cpp:1790-1865): two 68000s at 50 MHz/4, raster
/// 50 MHz/8 over 400x262 showing 320x224 (:1842), YM2151 + SegaPCM 315-5218 on
/// a stereo speaker (:1853-1863). Analog cabinet controls are not modelled.
pub const SEGA_XBOARD_DESCRIPTOR: ArcadeBoardDescriptor = ArcadeBoardDescriptor {
    id: ArcadeBoardId::SegaXBoard,
    display_name: "Sega X Board",
    admission: ArcadeBoardAdmission::HeldPendingRuntimeImplementation,
    program_memory_limit_bytes: None,
    media_format: ArcadeMediaFormat::SegaXBoardArchive,
    video: ArcadeVideoSpec {
        width: 320,
        height: 224,
        bytes_per_pixel: 4,
    },
    timing: ArcadeTimingSpec {
        frame_rate_numerator: 6_250_000,
        frame_rate_denominator: 104_800,
    },
    audio: ArcadeAudioSpec {
        sample_rate: 44_100,
        channels: 2,
    },
    input: ArcadeInputSpec {
        local_player_count: 1,
        action_button_count: 3,
        coin_slots: 2,
        has_start_buttons: true,
        has_service_button: false,
        has_dip_switches: false,
    },
};

pub const ARCADE_BOARD_DESCRIPTORS: &[ArcadeBoardDescriptor] = &[
    LGARC_M68K_V1_DESCRIPTOR,
    CAPCOM_CPS1_DESCRIPTOR,
    CAPCOM_CPS2_DESCRIPTOR,
    CAPCOM_CPS3_DESCRIPTOR,
    SNK_NEO_GEO_MVS_DESCRIPTOR,
    SEGA_SYSTEM16_DESCRIPTOR,
];

/// Backward-compatible alias for callers decoding stored board identities. New product routing
/// must use [`ARCADE_BOARD_DESCRIPTORS`] and its board-specific media formats.
pub const HISTORICAL_ARCADE_BOARD_DESCRIPTORS: &[ArcadeBoardDescriptor] = ARCADE_BOARD_DESCRIPTORS;

pub const fn board_descriptor(id: ArcadeBoardId) -> &'static ArcadeBoardDescriptor {
    match id {
        ArcadeBoardId::LgarcM68kV1 => &LGARC_M68K_V1_DESCRIPTOR,
        ArcadeBoardId::CapcomCps1 => &CAPCOM_CPS1_DESCRIPTOR,
        ArcadeBoardId::CapcomCps2 => &CAPCOM_CPS2_DESCRIPTOR,
        ArcadeBoardId::CapcomCps3 => &CAPCOM_CPS3_DESCRIPTOR,
        ArcadeBoardId::SnkNeoGeoMvs => &SNK_NEO_GEO_MVS_DESCRIPTOR,
        ArcadeBoardId::SegaSystem16 => &SEGA_SYSTEM16_DESCRIPTOR,
        ArcadeBoardId::SegaSystem18 => &SEGA_SYSTEM18_DESCRIPTOR,
        ArcadeBoardId::SegaXBoard => &SEGA_XBOARD_DESCRIPTOR,
        ArcadeBoardId::IgsPgm => &IGS_PGM_DESCRIPTOR,
        ArcadeBoardId::Cave => &CAVE_68K_DESCRIPTOR,
        ArcadeBoardId::Toaplan2 => &TOAPLAN_GP9001_DESCRIPTOR,
        ArcadeBoardId::KonamiTmnt => &KONAMI_68K_DESCRIPTOR,
        ArcadeBoardId::TaitoF3 => &TAITO_F3_020_DESCRIPTOR,
        ArcadeBoardId::NamcoPacman => &NAMCO_PACMAN_DESCRIPTOR,
        ArcadeBoardId::ToaplanSnowBros => &TOAPLAN_SNOWBROS_DESCRIPTOR,
        ArcadeBoardId::VideoSystemAeroFighters => &VIDEO_SYSTEM_AERO_FIGHTERS_DESCRIPTOR,
        ArcadeBoardId::Psikyo68020 => &PSIKYO_68020_DESCRIPTOR,
        ArcadeBoardId::KonamiContra => &KONAMI_CONTRA_DESCRIPTOR,
        ArcadeBoardId::Capcom1943 => &CAPCOM_1943_DESCRIPTOR,
        ArcadeBoardId::TechnosDoubleDragon => &TECHNOS_DOUBLE_DRAGON_DESCRIPTOR,
        ArcadeBoardId::TaitoBubbleBobble => &TAITO_BUBBLE_BOBBLE_DESCRIPTOR,
        ArcadeBoardId::SeibuRaiden => &SEIBU_RAIDEN_DESCRIPTOR,
        ArcadeBoardId::NamcoSystem12 => &NAMCO_SYSTEM12_DESCRIPTOR,
        ArcadeBoardId::IremM92 => &IREM_M92_DESCRIPTOR,
    }
}

pub const fn product_board_descriptor(id: ArcadeBoardId) -> Option<&'static ArcadeBoardDescriptor> {
    let descriptor = board_descriptor(id);
    match descriptor.admission {
        ArcadeBoardAdmission::RuntimeRegistered => Some(descriptor),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LgarcHeader {
    pub format_version: u8,
    pub game_title: String,
    pub board_id: ArcadeBoardId,
    pub program_offset: u32,
    pub entry_point: u32,
    pub load_address: u32,
    pub program_size: u32,
}

impl LgarcHeader {
    pub fn parse(image: &[u8]) -> Result<Self, LgarcFormatError> {
        let image_len = u64::try_from(image.len())
            .map_err(|_| LgarcFormatError::new("LGARC image length overflows u64"))?;
        Self::parse_with_len(image, image_len)
    }

    /// Parses a header prefix while validating all byte ranges against the complete image length.
    pub fn parse_with_len(header: &[u8], image_len: u64) -> Result<Self, LgarcFormatError> {
        if image_len > LGARC_MAX_IMAGE_BYTES {
            return Err(LgarcFormatError::new(format!(
                "LGARC image exceeds the {} byte limit",
                LGARC_MAX_IMAGE_BYTES
            )));
        }
        if header.len() < LGARC_HEADER_SIZE {
            return Err(LgarcFormatError::new(
                "LGARC image is shorter than its header",
            ));
        }
        if header[..LGARC_MAGIC.len()] != LGARC_MAGIC {
            return Err(LgarcFormatError::new("LGARC image is missing its magic"));
        }
        let format_version = header[FORMAT_VERSION_OFFSET];
        if format_version != LGARC_FORMAT_VERSION_V1 {
            return Err(LgarcFormatError::new(format!(
                "unsupported LGARC format version {format_version}"
            )));
        }
        if header[RESERVED_HEADER_START..RESERVED_HEADER_END]
            .iter()
            .any(|byte| *byte != 0)
        {
            return Err(LgarcFormatError::new(
                "LGARC v1 reserved header bytes must be zero",
            ));
        }

        let game_title = parse_label(&header[GAME_TITLE_RANGE.clone()], "game title")?;
        let board_name = parse_label(&header[BOARD_ID_RANGE.clone()], "board id")?;
        let board_id = ArcadeBoardId::parse(&board_name)?;
        if board_id != ArcadeBoardId::LgarcM68kV1 {
            return Err(LgarcFormatError::new(format!(
                "LGARC v1 does not carry the {board_id} media contract"
            )));
        }
        let program_offset = read_u32(header, PROGRAM_OFFSET_FIELD)?;
        let entry_point = read_u32(header, ENTRY_POINT_FIELD)?;
        let load_address = read_u32(header, LOAD_ADDRESS_FIELD)?;
        let program_size = read_u32(header, PROGRAM_SIZE_FIELD)?;

        if program_offset != LGARC_HEADER_SIZE as u32 {
            return Err(LgarcFormatError::new(format!(
                "LGARC v1 program offset must be {LGARC_HEADER_SIZE:#x}"
            )));
        }
        if program_size == 0 {
            return Err(LgarcFormatError::new("LGARC program size is zero"));
        }
        let program_end = u64::from(program_offset)
            .checked_add(u64::from(program_size))
            .ok_or_else(|| LgarcFormatError::new("LGARC program range overflows"))?;
        if program_end != image_len {
            return Err(LgarcFormatError::new(
                "LGARC v1 image must contain exactly one program payload",
            ));
        }

        let descriptor = board_descriptor(board_id);
        if load_address & 1 != 0 {
            return Err(LgarcFormatError::new(format!(
                "LGARC load address {load_address:#010x} is not 68000-aligned"
            )));
        }
        if program_size < 2 {
            return Err(LgarcFormatError::new(
                "LGARC program must contain at least one 68000 instruction word",
            ));
        }
        let load_end = load_address
            .checked_add(program_size)
            .ok_or_else(|| LgarcFormatError::new("LGARC load range overflows"))?;
        let program_memory_limit = descriptor.program_memory_limit_bytes.ok_or_else(|| {
            LgarcFormatError::new(format!(
                "{board_id} does not define an LGARC v1 program-memory contract"
            ))
        })?;
        if load_end > program_memory_limit {
            return Err(LgarcFormatError::new(format!(
                "LGARC program does not fit the {board_id} RAM map"
            )));
        }
        if entry_point & 1 != 0 {
            return Err(LgarcFormatError::new(format!(
                "LGARC entry point {entry_point:#010x} is not 68000-aligned"
            )));
        }
        let entry_end = entry_point
            .checked_add(2)
            .ok_or_else(|| LgarcFormatError::new("LGARC entry instruction range overflows"))?;
        if entry_point < load_address || entry_end > load_end {
            return Err(LgarcFormatError::new(format!(
                "LGARC entry point {entry_point:#010x} is outside its program payload"
            )));
        }

        Ok(Self {
            format_version,
            game_title,
            board_id,
            program_offset,
            entry_point,
            load_address,
            program_size,
        })
    }

    pub fn build_m68k_v1_image(
        game_title: &str,
        load_address: u32,
        entry_offset: u32,
        program: &[u8],
    ) -> Result<Vec<u8>, LgarcFormatError> {
        let program_size = u32::try_from(program.len())
            .map_err(|_| LgarcFormatError::new("LGARC program length overflows u32"))?;
        let entry_point = load_address
            .checked_add(entry_offset)
            .ok_or_else(|| LgarcFormatError::new("LGARC entry point overflows"))?;
        let header = Self {
            format_version: LGARC_FORMAT_VERSION_V1,
            game_title: game_title.to_string(),
            board_id: ArcadeBoardId::LgarcM68kV1,
            program_offset: LGARC_HEADER_SIZE as u32,
            entry_point,
            load_address,
            program_size,
        };
        let total_len = LGARC_HEADER_SIZE
            .checked_add(program.len())
            .ok_or_else(|| LgarcFormatError::new("LGARC image length overflows usize"))?;
        let mut image = vec![0_u8; total_len];
        image[..LGARC_HEADER_SIZE].copy_from_slice(&header.encode()?);
        image[LGARC_HEADER_SIZE..].copy_from_slice(program);
        Self::parse(&image)?;
        Ok(image)
    }

    pub fn encode(&self) -> Result<[u8; LGARC_HEADER_SIZE], LgarcFormatError> {
        let mut header = [0_u8; LGARC_HEADER_SIZE];
        header[..LGARC_MAGIC.len()].copy_from_slice(&LGARC_MAGIC);
        header[FORMAT_VERSION_OFFSET] = self.format_version;
        encode_label(
            &mut header[GAME_TITLE_RANGE],
            &self.game_title,
            "game title",
        )?;
        encode_label(
            &mut header[BOARD_ID_RANGE],
            self.board_id.as_str(),
            "board id",
        )?;
        header[PROGRAM_OFFSET_FIELD..PROGRAM_OFFSET_FIELD + 4]
            .copy_from_slice(&self.program_offset.to_le_bytes());
        header[ENTRY_POINT_FIELD..ENTRY_POINT_FIELD + 4]
            .copy_from_slice(&self.entry_point.to_le_bytes());
        header[LOAD_ADDRESS_FIELD..LOAD_ADDRESS_FIELD + 4]
            .copy_from_slice(&self.load_address.to_le_bytes());
        header[PROGRAM_SIZE_FIELD..PROGRAM_SIZE_FIELD + 4]
            .copy_from_slice(&self.program_size.to_le_bytes());
        Ok(header)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LgarcFormatError(String);

impl LgarcFormatError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for LgarcFormatError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for LgarcFormatError {}

fn read_u32(header: &[u8], offset: usize) -> Result<u32, LgarcFormatError> {
    let bytes = header
        .get(offset..offset + 4)
        .ok_or_else(|| LgarcFormatError::new(format!("LGARC field at {offset:#x} is truncated")))?;
    let bytes: [u8; 4] = bytes
        .try_into()
        .map_err(|_| LgarcFormatError::new(format!("LGARC field at {offset:#x} is malformed")))?;
    Ok(u32::from_le_bytes(bytes))
}

fn parse_label(bytes: &[u8], field: &str) -> Result<String, LgarcFormatError> {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    let label = std::str::from_utf8(&bytes[..end])
        .map_err(|_| LgarcFormatError::new(format!("LGARC {field} is not UTF-8")))?;
    if label.is_empty() || !label.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
        return Err(LgarcFormatError::new(format!(
            "LGARC {field} must be non-empty printable ASCII"
        )));
    }
    Ok(label.to_owned())
}

fn encode_label(target: &mut [u8], value: &str, field: &str) -> Result<(), LgarcFormatError> {
    if value.is_empty()
        || value.len() > target.len()
        || !value.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
    {
        return Err(LgarcFormatError::new(format!(
            "LGARC {field} must be 1..={} printable ASCII bytes",
            target.len()
        )));
    }
    target[..value.len()].copy_from_slice(value.as_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m68k_v1_builder_round_trips_a_valid_image() {
        let image = LgarcHeader::build_m68k_v1_image("HOME BREW", 0x100, 0, &[0x60, 0xfe]).unwrap();
        let header = LgarcHeader::parse(&image).unwrap();
        assert_eq!(header.game_title, "HOME BREW");
        assert_eq!(header.board_id, ArcadeBoardId::LgarcM68kV1);
        assert_eq!(header.entry_point, 0x100);
    }

    #[test]
    fn rejects_a_program_that_does_not_fit_the_board_ram() {
        let program = vec![0_u8; 256 * 1024];
        let error = LgarcHeader::build_m68k_v1_image("TOO LARGE", 2, 0, &program)
            .unwrap_err()
            .to_string();
        assert!(error.contains("RAM map"));
    }

    #[test]
    fn parses_header_prefix_against_the_declared_full_size() {
        let image = LgarcHeader::build_m68k_v1_image("HEADER", 0x100, 0, &[0x60, 0xfe]).unwrap();
        let header =
            LgarcHeader::parse_with_len(&image[..LGARC_HEADER_SIZE], image.len() as u64).unwrap();
        assert_eq!(header.program_size, 2);
    }

    #[test]
    fn pgm_is_recognized_but_unavailable_for_play() {
        assert_eq!(
            board_descriptor(ArcadeBoardId::IgsPgm).admission,
            ArcadeBoardAdmission::QuarantinedPendingIndependentProvenanceReview
        );
        assert!(product_board_descriptor(ArcadeBoardId::IgsPgm).is_none());
        assert_eq!(
            arcade_catalog_entry(ArcadeCatalogBoardRef::Product(ArcadeBoardId::IgsPgm))
                .availability,
            ArcadeCatalogAvailability::HeldPendingProductAdmission
        );
    }

    #[test]
    fn product_board_catalog_registers_cps1_with_its_own_archive_contract() {
        assert_eq!(ARCADE_BOARD_DESCRIPTORS.len(), 6);
        assert_eq!(ARCADE_BOARD_DESCRIPTORS[0].id, ArcadeBoardId::LgarcM68kV1);
        assert_eq!(ARCADE_BOARD_DESCRIPTORS[1].id, ArcadeBoardId::CapcomCps1);
        assert_eq!(
            CAPCOM_CPS1_DESCRIPTOR.admission,
            ArcadeBoardAdmission::RuntimeRegistered
        );
        assert_eq!(
            CAPCOM_CPS1_DESCRIPTOR.media_format,
            ArcadeMediaFormat::Cps1Archive
        );
        assert_eq!(
            CAPCOM_CPS1_DESCRIPTOR.timing,
            ArcadeTimingSpec {
                frame_rate_numerator: 15_625,
                frame_rate_denominator: 262,
            }
        );
        assert_eq!(
            product_board_descriptor(ArcadeBoardId::CapcomCps1),
            Some(&CAPCOM_CPS1_DESCRIPTOR)
        );
        assert_eq!(
            ArcadeBoardId::parse("capcom_cps1").unwrap(),
            ArcadeBoardId::CapcomCps1
        );
        assert_eq!(
            ArcadeBoardId::parse_historical("capcom_cps1").unwrap(),
            ArcadeBoardId::CapcomCps1
        );
    }
}
