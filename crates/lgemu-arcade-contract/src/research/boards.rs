//! Research descriptors for boards that have a clean-room research core but no
//! product registration: Cave 68000, Taito F3 and Toaplan 2.
//!
//! Each entry reuses the caller-supplied structural binding evidence. None of
//! them is an [`crate::ArcadeBoardId`], so no archive becomes importable and no
//! board becomes launchable or LINK-eligible by being listed here.

use super::{
    ArcadeResearchBoardDescriptor, ArcadeResearchBoardFamilyId, ArcadeResearchBoardId,
    ArcadeResearchBoardStatus, ArcadeResearchCatalogEntry,
    caller_supplied_structural_set_binding_research_catalog_entry,
};

/// Cave 68000 + YMZ280B boards (MAME `atlus/cave.cpp`), e.g. `ddonpach`.
pub const CAVE_RESEARCH_DESCRIPTOR: ArcadeResearchBoardDescriptor =
    ArcadeResearchBoardDescriptor {
        id: ArcadeResearchBoardId::Cave,
        display_name: "Cave 68000 Research",
        status: ArcadeResearchBoardStatus::Unregistered,
    };

/// Taito F3 package system (MAME `taito/taito_f3.cpp`), e.g. `dariusg`.
pub const TAITO_F3_RESEARCH_DESCRIPTOR: ArcadeResearchBoardDescriptor =
    ArcadeResearchBoardDescriptor {
        id: ArcadeResearchBoardId::TaitoF3,
        display_name: "Taito F3 Research",
        status: ArcadeResearchBoardStatus::Unregistered,
    };

/// Toaplan 2 GP9001 boards (MAME `toaplan/*.cpp`), e.g. `batsugun`.
pub const TOAPLAN2_RESEARCH_DESCRIPTOR: ArcadeResearchBoardDescriptor =
    ArcadeResearchBoardDescriptor {
        id: ArcadeResearchBoardId::Toaplan2,
        display_name: "Toaplan 2 Research",
        status: ArcadeResearchBoardStatus::Unregistered,
    };

pub const CAVE_RESEARCH_CATALOG_ENTRY: ArcadeResearchCatalogEntry =
    caller_supplied_structural_set_binding_research_catalog_entry(
        CAVE_RESEARCH_DESCRIPTOR,
        ArcadeResearchBoardFamilyId::Cave,
    );

pub const TAITO_F3_RESEARCH_CATALOG_ENTRY: ArcadeResearchCatalogEntry =
    caller_supplied_structural_set_binding_research_catalog_entry(
        TAITO_F3_RESEARCH_DESCRIPTOR,
        ArcadeResearchBoardFamilyId::TaitoF3,
    );

pub const TOAPLAN2_RESEARCH_CATALOG_ENTRY: ArcadeResearchCatalogEntry =
    caller_supplied_structural_set_binding_research_catalog_entry(
        TOAPLAN2_RESEARCH_DESCRIPTOR,
        ArcadeResearchBoardFamilyId::Toaplan2,
    );