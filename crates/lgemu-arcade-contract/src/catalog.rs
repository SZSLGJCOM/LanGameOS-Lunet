//! Read-only Arcade catalog across product and research boundaries.
//!
//! This catalog is intentionally descriptive. A research entry cannot become a
//! product board through this type: callers must handle the tagged identity and
//! media identity uses [`crate::ArcadeBoardId`]; import, local launch and LINK
//! admission remain separate checks at their actual entry points.

use crate::{
    ArcadeBoardId, ArcadeResearchBoardDescriptor, ArcadeResearchBoardId, CAPCOM_CPS1_DESCRIPTOR,
    CAPCOM_CPS2_DESCRIPTOR, CAPCOM_CPS3_DESCRIPTOR, CAVE_RESEARCH_DESCRIPTOR, IGS_PGM_DESCRIPTOR,
    KONAMI_TMNT_RESEARCH_DESCRIPTOR, LGARC_M68K_V1_DESCRIPTOR, SEGA_SYSTEM16_DESCRIPTOR,
    SEGA_SYSTEM18_DESCRIPTOR, SEGA_XBOARD_DESCRIPTOR, SNK_NEO_GEO_MVS_DESCRIPTOR,
    TAITO_F3_RESEARCH_DESCRIPTOR, TOAPLAN2_RESEARCH_DESCRIPTOR,
};

/// A catalog identity that preserves the product/research boundary.
///
/// `Research` deliberately carries [`ArcadeResearchBoardId`] rather than an
/// optional product id, so it cannot select a product media format or runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArcadeCatalogBoardRef {
    Product(ArcadeBoardId),
    Research(ArcadeResearchBoardId),
}

impl ArcadeCatalogBoardRef {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Product(id) => id.as_str(),
            Self::Research(id) => id.as_str(),
        }
    }
}

/// Runtime registration of a catalog entry, not launch or compatibility approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArcadeCatalogAvailability {
    RuntimeRegistered,
    /// Product board wired end to end but held by its product admission gate.
    HeldPendingProductAdmission,
    /// Product identity whose board runtime is not implemented yet.
    HeldPendingRuntimeImplementation,
    ResearchOnly,
}

/// Immutable catalog metadata only.
///
/// This type does not expose media admission, import, launch, or runtime
/// construction APIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeCatalogEntry {
    pub board: ArcadeCatalogBoardRef,
    pub display_name: &'static str,
    pub availability: ArcadeCatalogAvailability,
}

const LGARC_M68K_V1_CATALOG_ENTRY: ArcadeCatalogEntry = ArcadeCatalogEntry {
    board: ArcadeCatalogBoardRef::Product(ArcadeBoardId::LgarcM68kV1),
    display_name: LGARC_M68K_V1_DESCRIPTOR.display_name,
    availability: ArcadeCatalogAvailability::RuntimeRegistered,
};

const CAPCOM_CPS1_CATALOG_ENTRY: ArcadeCatalogEntry = ArcadeCatalogEntry {
    board: ArcadeCatalogBoardRef::Product(ArcadeBoardId::CapcomCps1),
    display_name: CAPCOM_CPS1_DESCRIPTOR.display_name,
    availability: ArcadeCatalogAvailability::RuntimeRegistered,
};

const CAPCOM_CPS2_CATALOG_ENTRY: ArcadeCatalogEntry = ArcadeCatalogEntry {
    board: ArcadeCatalogBoardRef::Product(ArcadeBoardId::CapcomCps2),
    display_name: CAPCOM_CPS2_DESCRIPTOR.display_name,
    availability: ArcadeCatalogAvailability::RuntimeRegistered,
};

const CAPCOM_CPS3_CATALOG_ENTRY: ArcadeCatalogEntry = ArcadeCatalogEntry {
    board: ArcadeCatalogBoardRef::Product(ArcadeBoardId::CapcomCps3),
    display_name: CAPCOM_CPS3_DESCRIPTOR.display_name,
    availability: ArcadeCatalogAvailability::RuntimeRegistered,
};

const SNK_NEO_GEO_MVS_CATALOG_ENTRY: ArcadeCatalogEntry = ArcadeCatalogEntry {
    board: ArcadeCatalogBoardRef::Product(ArcadeBoardId::SnkNeoGeoMvs),
    display_name: SNK_NEO_GEO_MVS_DESCRIPTOR.display_name,
    availability: ArcadeCatalogAvailability::RuntimeRegistered,
};

const SEGA_SYSTEM16_CATALOG_ENTRY: ArcadeCatalogEntry = ArcadeCatalogEntry {
    board: ArcadeCatalogBoardRef::Product(ArcadeBoardId::SegaSystem16),
    display_name: SEGA_SYSTEM16_DESCRIPTOR.display_name,
    availability: ArcadeCatalogAvailability::RuntimeRegistered,
};

const fn runtime_entry(descriptor: crate::ArcadeBoardDescriptor) -> ArcadeCatalogEntry {
    ArcadeCatalogEntry {
        board: ArcadeCatalogBoardRef::Product(descriptor.id),
        display_name: descriptor.display_name,
        availability: if crate::product_board_descriptor(descriptor.id).is_some() {
            ArcadeCatalogAvailability::RuntimeRegistered
        } else {
            ArcadeCatalogAvailability::HeldPendingRuntimeImplementation
        },
    }
}

const SEGA_SYSTEM18_CATALOG_ENTRY: ArcadeCatalogEntry = runtime_entry(SEGA_SYSTEM18_DESCRIPTOR);
const CAVE_68K_ENTRY: ArcadeCatalogEntry = runtime_entry(crate::CAVE_68K_DESCRIPTOR);
const TOAPLAN_GP9001_ENTRY: ArcadeCatalogEntry = runtime_entry(crate::TOAPLAN_GP9001_DESCRIPTOR);
const KONAMI_68K_ENTRY: ArcadeCatalogEntry = runtime_entry(crate::KONAMI_68K_DESCRIPTOR);
const TAITO_F3_020_ENTRY: ArcadeCatalogEntry = runtime_entry(crate::TAITO_F3_020_DESCRIPTOR);
const NAMCO_PACMAN_ENTRY: ArcadeCatalogEntry = runtime_entry(crate::NAMCO_PACMAN_DESCRIPTOR);
const TOAPLAN_SNOWBROS_ENTRY: ArcadeCatalogEntry =
    runtime_entry(crate::TOAPLAN_SNOWBROS_DESCRIPTOR);
const VIDEO_SYSTEM_AERO_FIGHTERS_ENTRY: ArcadeCatalogEntry =
    runtime_entry(crate::VIDEO_SYSTEM_AERO_FIGHTERS_DESCRIPTOR);
const PSIKYO_68020_ENTRY: ArcadeCatalogEntry = runtime_entry(crate::PSIKYO_68020_DESCRIPTOR);
const KONAMI_CONTRA_ENTRY: ArcadeCatalogEntry = runtime_entry(crate::KONAMI_CONTRA_DESCRIPTOR);
const CAPCOM_1943_ENTRY: ArcadeCatalogEntry = runtime_entry(crate::CAPCOM_1943_DESCRIPTOR);
const TECHNOS_DOUBLE_DRAGON_ENTRY: ArcadeCatalogEntry =
    runtime_entry(crate::TECHNOS_DOUBLE_DRAGON_DESCRIPTOR);
const TAITO_BUBBLE_BOBBLE_ENTRY: ArcadeCatalogEntry =
    runtime_entry(crate::TAITO_BUBBLE_BOBBLE_DESCRIPTOR);
const SEIBU_RAIDEN_ENTRY: ArcadeCatalogEntry = runtime_entry(crate::SEIBU_RAIDEN_DESCRIPTOR);
const NAMCO_SYSTEM12_ENTRY: ArcadeCatalogEntry = runtime_entry(crate::NAMCO_SYSTEM12_DESCRIPTOR);
const IREM_M92_ENTRY: ArcadeCatalogEntry = runtime_entry(crate::IREM_M92_DESCRIPTOR);

const SEGA_XBOARD_CATALOG_ENTRY: ArcadeCatalogEntry = ArcadeCatalogEntry {
    board: ArcadeCatalogBoardRef::Product(ArcadeBoardId::SegaXBoard),
    display_name: SEGA_XBOARD_DESCRIPTOR.display_name,
    availability: ArcadeCatalogAvailability::HeldPendingRuntimeImplementation,
};

const IGS_PGM_CATALOG_ENTRY: ArcadeCatalogEntry = ArcadeCatalogEntry {
    board: ArcadeCatalogBoardRef::Product(ArcadeBoardId::IgsPgm),
    display_name: IGS_PGM_DESCRIPTOR.display_name,
    availability: ArcadeCatalogAvailability::HeldPendingProductAdmission,
};

const fn research_catalog_entry(descriptor: ArcadeResearchBoardDescriptor) -> ArcadeCatalogEntry {
    ArcadeCatalogEntry {
        board: ArcadeCatalogBoardRef::Research(descriptor.id),
        display_name: descriptor.display_name,
        availability: ArcadeCatalogAvailability::ResearchOnly,
    }
}

const KONAMI_TMNT_CATALOG_ENTRY: ArcadeCatalogEntry =
    research_catalog_entry(KONAMI_TMNT_RESEARCH_DESCRIPTOR);
const CAVE_CATALOG_ENTRY: ArcadeCatalogEntry = research_catalog_entry(CAVE_RESEARCH_DESCRIPTOR);
const TAITO_F3_CATALOG_ENTRY: ArcadeCatalogEntry =
    research_catalog_entry(TAITO_F3_RESEARCH_DESCRIPTOR);
const TOAPLAN2_CATALOG_ENTRY: ArcadeCatalogEntry =
    research_catalog_entry(TOAPLAN2_RESEARCH_DESCRIPTOR);

/// Exhaustive, read-only board catalog.
///
/// Product and research entries share a listing for inspection only. Consumers
/// must retain [`ArcadeCatalogBoardRef`] rather than flattening it to a string.
pub const ARCADE_CATALOG: &[ArcadeCatalogEntry] = &[
    LGARC_M68K_V1_CATALOG_ENTRY,
    CAPCOM_CPS1_CATALOG_ENTRY,
    CAPCOM_CPS2_CATALOG_ENTRY,
    CAPCOM_CPS3_CATALOG_ENTRY,
    SNK_NEO_GEO_MVS_CATALOG_ENTRY,
    SEGA_SYSTEM16_CATALOG_ENTRY,
    SEGA_SYSTEM18_CATALOG_ENTRY,
    CAVE_68K_ENTRY,
    TOAPLAN_GP9001_ENTRY,
    KONAMI_68K_ENTRY,
    TAITO_F3_020_ENTRY,
    NAMCO_PACMAN_ENTRY,
    TOAPLAN_SNOWBROS_ENTRY,
    VIDEO_SYSTEM_AERO_FIGHTERS_ENTRY,
    PSIKYO_68020_ENTRY,
    KONAMI_CONTRA_ENTRY,
    CAPCOM_1943_ENTRY,
    TECHNOS_DOUBLE_DRAGON_ENTRY,
    TAITO_BUBBLE_BOBBLE_ENTRY,
    SEIBU_RAIDEN_ENTRY,
    NAMCO_SYSTEM12_ENTRY,
    IREM_M92_ENTRY,
    SEGA_XBOARD_CATALOG_ENTRY,
    IGS_PGM_CATALOG_ENTRY,
    KONAMI_TMNT_CATALOG_ENTRY,
    CAVE_CATALOG_ENTRY,
    TAITO_F3_CATALOG_ENTRY,
    TOAPLAN2_CATALOG_ENTRY,
];

/// Resolves immutable catalog metadata without media admission or runtime dispatch.
pub const fn arcade_catalog_entry(board: ArcadeCatalogBoardRef) -> &'static ArcadeCatalogEntry {
    match board {
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::LgarcM68kV1) => &LGARC_M68K_V1_CATALOG_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::CapcomCps1) => &CAPCOM_CPS1_CATALOG_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::CapcomCps2) => &CAPCOM_CPS2_CATALOG_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::CapcomCps3) => &CAPCOM_CPS3_CATALOG_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::SnkNeoGeoMvs) => {
            &SNK_NEO_GEO_MVS_CATALOG_ENTRY
        }
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::SegaSystem16) => &SEGA_SYSTEM16_CATALOG_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::SegaSystem18) => &SEGA_SYSTEM18_CATALOG_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::Cave) => &CAVE_68K_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::Toaplan2) => &TOAPLAN_GP9001_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::KonamiTmnt) => &KONAMI_68K_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::TaitoF3) => &TAITO_F3_020_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::NamcoPacman) => &NAMCO_PACMAN_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::ToaplanSnowBros) => &TOAPLAN_SNOWBROS_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::VideoSystemAeroFighters) => {
            &VIDEO_SYSTEM_AERO_FIGHTERS_ENTRY
        }
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::Psikyo68020) => &PSIKYO_68020_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::KonamiContra) => &KONAMI_CONTRA_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::Capcom1943) => &CAPCOM_1943_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::TechnosDoubleDragon) => {
            &TECHNOS_DOUBLE_DRAGON_ENTRY
        }
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::TaitoBubbleBobble) => {
            &TAITO_BUBBLE_BOBBLE_ENTRY
        }
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::SeibuRaiden) => &SEIBU_RAIDEN_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::NamcoSystem12) => &NAMCO_SYSTEM12_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::IremM92) => &IREM_M92_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::SegaXBoard) => &SEGA_XBOARD_CATALOG_ENTRY,
        ArcadeCatalogBoardRef::Product(ArcadeBoardId::IgsPgm) => &IGS_PGM_CATALOG_ENTRY,
        ArcadeCatalogBoardRef::Research(ArcadeResearchBoardId::KonamiTmnt) => {
            &KONAMI_TMNT_CATALOG_ENTRY
        }
        ArcadeCatalogBoardRef::Research(ArcadeResearchBoardId::Cave) => &CAVE_CATALOG_ENTRY,
        ArcadeCatalogBoardRef::Research(ArcadeResearchBoardId::TaitoF3) => &TAITO_F3_CATALOG_ENTRY,
        ArcadeCatalogBoardRef::Research(ArcadeResearchBoardId::Toaplan2) => &TOAPLAN2_CATALOG_ENTRY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_catalog_keeps_research_out_of_product_board_ids() {
        for descriptor in crate::ARCADE_RESEARCH_BOARD_DESCRIPTORS {
            let entry = arcade_catalog_entry(ArcadeCatalogBoardRef::Research(descriptor.id));

            assert_eq!(entry.availability, ArcadeCatalogAvailability::ResearchOnly);
            assert_eq!(entry.board, ArcadeCatalogBoardRef::Research(descriptor.id));
            assert_eq!(entry.display_name, descriptor.display_name);
            assert!(ArcadeBoardId::parse(entry.board.as_str()).is_err());
        }
    }

    #[test]
    fn catalog_lists_every_registered_product_and_research_identity_once() {
        assert_eq!(
            ARCADE_CATALOG.len(),
            crate::ARCADE_BOARD_DESCRIPTORS.len()
                + crate::ARCADE_HELD_BOARD_DESCRIPTORS.len()
                + crate::ARCADE_RUNTIME_PENDING_BOARD_DESCRIPTORS.len()
                + crate::ARCADE_RESEARCH_BOARD_DESCRIPTORS.len()
        );
        for descriptor in crate::ARCADE_HELD_BOARD_DESCRIPTORS {
            assert!(crate::product_board_descriptor(descriptor.id).is_none());
            assert!(ARCADE_CATALOG.iter().any(|entry| {
                entry.board == ArcadeCatalogBoardRef::Product(descriptor.id)
                    && entry.availability == ArcadeCatalogAvailability::HeldPendingProductAdmission
            }));
        }
        for descriptor in crate::ARCADE_RUNTIME_PENDING_BOARD_DESCRIPTORS {
            assert!(crate::product_board_descriptor(descriptor.id).is_none());
            assert!(ARCADE_CATALOG.iter().any(|entry| {
                entry.board == ArcadeCatalogBoardRef::Product(descriptor.id)
                    && entry.availability
                        == ArcadeCatalogAvailability::HeldPendingRuntimeImplementation
            }));
        }
        assert_eq!(
            ARCADE_CATALOG
                .iter()
                .filter(|entry| entry.availability
                    == ArcadeCatalogAvailability::HeldPendingProductAdmission)
                .count(),
            crate::ARCADE_HELD_BOARD_DESCRIPTORS.len()
        );
        assert_eq!(
            ARCADE_CATALOG
                .iter()
                .filter(|entry| entry.availability
                    == ArcadeCatalogAvailability::HeldPendingRuntimeImplementation)
                .count(),
            crate::ARCADE_RUNTIME_PENDING_BOARD_DESCRIPTORS.len()
        );
        assert_eq!(
            ARCADE_CATALOG
                .iter()
                .filter(|entry| entry.availability == ArcadeCatalogAvailability::RuntimeRegistered)
                .count(),
            crate::ARCADE_BOARD_DESCRIPTORS.len()
        );
        assert_eq!(
            ARCADE_CATALOG
                .iter()
                .filter(|entry| entry.availability == ArcadeCatalogAvailability::ResearchOnly)
                .count(),
            crate::ARCADE_RESEARCH_BOARD_DESCRIPTORS.len()
        );
        for descriptor in crate::ARCADE_BOARD_DESCRIPTORS {
            assert!(ARCADE_CATALOG.iter().any(|entry| {
                entry.board == ArcadeCatalogBoardRef::Product(descriptor.id)
                    && entry.availability == ArcadeCatalogAvailability::RuntimeRegistered
            }));
        }
        for descriptor in crate::ARCADE_RESEARCH_BOARD_DESCRIPTORS {
            assert!(ARCADE_CATALOG.iter().any(|entry| {
                entry.board == ArcadeCatalogBoardRef::Research(descriptor.id)
                    && entry.availability == ArcadeCatalogAvailability::ResearchOnly
            }));
        }
        assert_eq!(
            arcade_catalog_entry(ArcadeCatalogBoardRef::Product(ArcadeBoardId::CapcomCps1)),
            &CAPCOM_CPS1_CATALOG_ENTRY
        );
    }

    #[test]
    fn registered_identities_round_trip_and_match_admission() {
        for descriptor in crate::ARCADE_BOARD_DESCRIPTORS {
            assert_eq!(
                ArcadeBoardId::parse(descriptor.id.as_str()).unwrap(),
                descriptor.id
            );
            assert_eq!(
                crate::product_board_descriptor(descriptor.id),
                Some(descriptor)
            );
        }
    }

    #[test]
    fn only_boards_without_compiled_runtimes_are_held() {
        let check = |name: &str, id: ArcadeBoardId, media| {
            assert_eq!(ArcadeBoardId::parse(name).unwrap(), id);
            assert_eq!(id.as_str(), name);
            let descriptor = crate::board_descriptor(id);
            assert_eq!(descriptor.media_format, media);
            assert_eq!(
                descriptor.admission,
                crate::ArcadeBoardAdmission::HeldPendingRuntimeImplementation
            );
            assert!(crate::product_board_descriptor(id).is_none());
            assert_eq!(
                arcade_catalog_entry(ArcadeCatalogBoardRef::Product(id)).availability,
                ArcadeCatalogAvailability::HeldPendingRuntimeImplementation
            );
        };
        check(
            "sega_system18",
            ArcadeBoardId::SegaSystem18,
            crate::ArcadeMediaFormat::SegaSystem18Archive,
        );
        check(
            "sega_xboard",
            ArcadeBoardId::SegaXBoard,
            crate::ArcadeMediaFormat::SegaXBoardArchive,
        );
    }
}
