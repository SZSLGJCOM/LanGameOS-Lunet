//! Research board catalog tests (moved out of `research.rs` to keep it under
//! the 500-line source target).

use super::*;
use crate::ArcadeBoardId;

#[test]
fn research_catalog_lookup_is_exhaustive_and_constant_indexed() {
    assert_eq!(
        ARCADE_RESEARCH_CATALOG.len(),
        ArcadeResearchBoardId::ALL.len()
    );
    for (index, id) in ArcadeResearchBoardId::ALL.into_iter().enumerate() {
        let entry = arcade_research_catalog_entry(id);
        assert_eq!(entry.board.id, id);
        assert_eq!(entry, &ARCADE_RESEARCH_CATALOG[index]);
        assert_eq!(
            arcade_research_board_descriptor(id),
            &ARCADE_RESEARCH_BOARD_DESCRIPTORS[index]
        );
    }
}

#[test]
fn structural_binding_board_candidates_remain_nonlaunchable_without_physical_media_claims() {
    for (id, family) in [
        (
            ArcadeResearchBoardId::KonamiTmnt,
            ArcadeResearchBoardFamilyId::KonamiTmnt,
        ),
        (ArcadeResearchBoardId::Cave, ArcadeResearchBoardFamilyId::Cave),
        (ArcadeResearchBoardId::TaitoF3, ArcadeResearchBoardFamilyId::TaitoF3),
        (
            ArcadeResearchBoardId::Toaplan2,
            ArcadeResearchBoardFamilyId::Toaplan2,
        ),
    ] {
        let entry = arcade_research_catalog_entry(id);

        assert_eq!(entry.family, family);
        assert_eq!(
            entry.media_dependencies(),
            CALLER_SUPPLIED_STRUCTURAL_BINDING_MEDIA_DEPENDENCIES
        );
        assert_eq!(entry.board.status, ArcadeResearchBoardStatus::Unregistered);
        assert_eq!(
            entry.product_launch_gate(),
            ArcadeResearchProductLaunchGate::DeniedUntilProductBoardRegistration
        );
        assert!(ArcadeBoardId::parse(id.as_str()).is_err());
        assert_eq!(
            entry.media_identity.kind,
            ArcadeResearchMediaIdentityKind::CallerSuppliedStructuralSetBinding
        );
        assert!(entry.media_identity.binds_selected_set);
        assert!(!entry.media_identity.binds_archive_length);
        assert!(!entry.media_identity.binds_archive_sha256);
        assert!(!entry.media_identity.binds_selected_key_sha256);
        let media_identity = entry.evidence(ArcadeResearchDeviceStage::MediaIdentity);
        assert_eq!(
            media_identity.status,
            ArcadeResearchEvidenceStatus::ResearchFoundation
        );
        assert!(media_identity.scope.contains("caller-supplied structural"));
        assert!(
            media_identity
                .scope
                .contains("does not authenticate provenance")
        );
        assert!(entry.media_dependencies().iter().any(|dependency| {
            dependency.kind == ArcadeResearchMediaDependencyKind::BoardManifest
                && dependency.requirement == ArcadeResearchMediaDependencyRequirement::Required
        }));
        assert!(entry.media_dependencies().iter().any(|dependency| {
            dependency.kind == ArcadeResearchMediaDependencyKind::SelectedSetArchive
                && dependency.requirement == ArcadeResearchMediaDependencyRequirement::Required
        }));
        assert!(entry.media_dependencies().iter().any(|dependency| {
            dependency.kind == ArcadeResearchMediaDependencyKind::DeclaredArchiveDependency
                && dependency.requirement
                    == ArcadeResearchMediaDependencyRequirement::RequiredWhenDeclaredByManifest
        }));
        assert!(
            entry
                .media_dependencies()
                .iter()
                .all(|dependency| !dependency.scope.trim().is_empty())
        );
        assert!(!entry.media_dependencies().iter().any(|dependency| {
            dependency.kind == ArcadeResearchMediaDependencyKind::DeclaredChdChain
        }));

        for stage in ArcadeResearchDeviceStage::ALL {
            let expected = match stage {
                ArcadeResearchDeviceStage::MediaIdentity => {
                    ArcadeResearchEvidenceStatus::ResearchFoundation
                }
                ArcadeResearchDeviceStage::ProductIntegration => {
                    ArcadeResearchEvidenceStatus::Blocked
                }
                _ => ArcadeResearchEvidenceStatus::Missing,
            };
            assert_eq!(entry.evidence(stage).status, expected);
        }
    }
}

#[test]
fn every_research_stage_has_one_ordered_nonempty_evidence_record() {
    for entry in ARCADE_RESEARCH_CATALOG {
        assert_eq!(
            entry.stage_evidence().len(),
            ArcadeResearchDeviceStage::COUNT
        );
        for (index, stage) in ArcadeResearchDeviceStage::ALL.into_iter().enumerate() {
            let evidence = entry.evidence(stage);
            assert_eq!(evidence.stage, stage);
            assert_eq!(evidence, &entry.stage_evidence()[index]);
            assert!(!evidence.scope.trim().is_empty());
        }
    }
}

#[test]
fn cave_taito_f3_and_toaplan2_are_registered_only_as_research_boards() {
    assert_eq!(
        ArcadeResearchBoardId::ALL,
        [
            ArcadeResearchBoardId::KonamiTmnt,
            ArcadeResearchBoardId::Cave,
            ArcadeResearchBoardId::TaitoF3,
            ArcadeResearchBoardId::Toaplan2,
        ]
    );
    for (id, expected, display_name) in [
        (ArcadeResearchBoardId::Cave, "cave", "Cave 68000 Research"),
        (ArcadeResearchBoardId::TaitoF3, "taito_f3", "Taito F3 Research"),
        (ArcadeResearchBoardId::Toaplan2, "toaplan2", "Toaplan 2 Research"),
    ] {
        assert_eq!(id.as_str(), expected);
        assert_eq!(arcade_research_catalog_entry(id).family.as_str(), expected);
        let descriptor = arcade_research_board_descriptor(id);
        assert_eq!(descriptor.id, id);
        assert_eq!(descriptor.display_name, display_name);
        assert!(ArcadeBoardId::parse(expected).is_err());
    }
}