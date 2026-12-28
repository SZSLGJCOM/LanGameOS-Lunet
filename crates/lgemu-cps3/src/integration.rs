//! Local launch / room authorization and independent CPS-3 compatibility evidence.
//!
//! Local play and the shared-console rollback room are authorized for the explicitly mapped
//! sets. Neither certifies commercial compatibility.

pub const CPS3_CORE_EVIDENCE_CONTRACT_ID: &str = "langameos.cps3.core-evidence.v1";

/// A release-critical prerequisite for registering CPS-3 with the Arcade
/// facade. Every item is board-specific and must be independently evidenced.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps3IntegrationGate {
    SourceAndLicenseReview,
    /// Requires reviewed set/region records. Fixed no-CD research profiles and
    /// synthetic fixtures do not satisfy this product gate by themselves.
    ApprovedContentManifest,
    IndependentMediaFixtures,
    CpuVideoAudioLifecycle,
    StateAndDeterminism,
    LocalLaunchAuthorization,
    BoardAwareRoomIdentity,
    LocalAndLinkedEvidence,
}

pub const CPS3_REQUIRED_PRODUCT_GATES: [Cps3IntegrationGate; 8] = [
    Cps3IntegrationGate::SourceAndLicenseReview,
    Cps3IntegrationGate::ApprovedContentManifest,
    Cps3IntegrationGate::IndependentMediaFixtures,
    Cps3IntegrationGate::CpuVideoAudioLifecycle,
    Cps3IntegrationGate::StateAndDeterminism,
    Cps3IntegrationGate::LocalLaunchAuthorization,
    Cps3IntegrationGate::BoardAwareRoomIdentity,
    Cps3IntegrationGate::LocalAndLinkedEvidence,
];

/// Core-local evidence tracked separately from product integration. A
/// research fixture can exercise a boundary without satisfying the product
/// gate for reviewed implementations and board evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps3CoreEvidenceGate {
    OpcodeDataDualView,
    EncryptedOpcodePreparation,
    CompleteMainCpuLifecycle,
    BoardVideoRenderer,
    ResearchAudioHleMix,
    ResearchAudioSamplePlayback,
    ResearchAudioMixOutput,
    VersionedCombinedDeterministicState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps3CoreEvidenceStatus {
    /// Exercised only by self-authored plaintext fixtures. This is useful
    /// regression evidence but is never product evidence.
    SelfAuthoredFixtureOnly,
    /// A narrowly licensed / research implementation exists, but its
    /// source-matrix row is not product approved and no board-level
    /// compatibility evidence has been accepted.
    LicensedResearchImplementation,
    MissingReviewedImplementation,
    /// Reserved for a future atomic migration that carries reviewed
    /// implementation provenance and board-level evidence.
    ReviewedProductEvidence,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps3CoreEvidenceBlocker {
    EncryptedOpcodeProductEvidenceUnavailable,
    MainCpuInstructionAndExceptionCoverageIncomplete,
    /// Research composite (opaque sprite/tilemap preview + SS/FG overlay) is
    /// not product video: alpha blend, palette-fade effects, and fullscreen
    /// CRTC zoom remain research-attributed gaps.
    ResearchCompositeFramebufferNotProductQualified,
    ResearchAudioPathNotProductQualified,
    ResearchAudioOutputNotProductQualified,
    NoVersionedCombinedBoardState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps3CoreEvidenceAssessment {
    pub gate: Cps3CoreEvidenceGate,
    pub status: Cps3CoreEvidenceStatus,
    pub blocker: Option<Cps3CoreEvidenceBlocker>,
}

impl Cps3CoreEvidenceAssessment {
    /// Only reviewed product evidence can satisfy this local gate. Current
    /// assessments contain no such state.
    pub const fn satisfies_product_registration(self) -> bool {
        matches!(self.status, Cps3CoreEvidenceStatus::ReviewedProductEvidence)
    }
}

pub const CPS3_CORE_EVIDENCE_ASSESSMENTS: [Cps3CoreEvidenceAssessment; 8] = [
    Cps3CoreEvidenceAssessment {
        gate: Cps3CoreEvidenceGate::OpcodeDataDualView,
        status: Cps3CoreEvidenceStatus::LicensedResearchImplementation,
        blocker: Some(Cps3CoreEvidenceBlocker::EncryptedOpcodeProductEvidenceUnavailable),
    },
    Cps3CoreEvidenceAssessment {
        gate: Cps3CoreEvidenceGate::EncryptedOpcodePreparation,
        status: Cps3CoreEvidenceStatus::LicensedResearchImplementation,
        blocker: Some(Cps3CoreEvidenceBlocker::EncryptedOpcodeProductEvidenceUnavailable),
    },
    Cps3CoreEvidenceAssessment {
        gate: Cps3CoreEvidenceGate::CompleteMainCpuLifecycle,
        status: Cps3CoreEvidenceStatus::MissingReviewedImplementation,
        blocker: Some(Cps3CoreEvidenceBlocker::MainCpuInstructionAndExceptionCoverageIncomplete),
    },
    Cps3CoreEvidenceAssessment {
        gate: Cps3CoreEvidenceGate::BoardVideoRenderer,
        status: Cps3CoreEvidenceStatus::LicensedResearchImplementation,
        blocker: Some(Cps3CoreEvidenceBlocker::ResearchCompositeFramebufferNotProductQualified),
    },
    Cps3CoreEvidenceAssessment {
        gate: Cps3CoreEvidenceGate::ResearchAudioHleMix,
        status: Cps3CoreEvidenceStatus::LicensedResearchImplementation,
        blocker: Some(Cps3CoreEvidenceBlocker::ResearchAudioPathNotProductQualified),
    },
    Cps3CoreEvidenceAssessment {
        gate: Cps3CoreEvidenceGate::ResearchAudioSamplePlayback,
        status: Cps3CoreEvidenceStatus::LicensedResearchImplementation,
        blocker: Some(Cps3CoreEvidenceBlocker::ResearchAudioPathNotProductQualified),
    },
    Cps3CoreEvidenceAssessment {
        gate: Cps3CoreEvidenceGate::ResearchAudioMixOutput,
        status: Cps3CoreEvidenceStatus::LicensedResearchImplementation,
        blocker: Some(Cps3CoreEvidenceBlocker::ResearchAudioOutputNotProductQualified),
    },
    Cps3CoreEvidenceAssessment {
        gate: Cps3CoreEvidenceGate::VersionedCombinedDeterministicState,
        status: Cps3CoreEvidenceStatus::SelfAuthoredFixtureOnly,
        blocker: None,
    },
];

/// Explicit local launch permission does not claim board compatibility or LINK qualification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps3ProductStatus {
    LocalProductAllowed {
        missing_gates: &'static [Cps3IntegrationGate],
    },
}

impl Cps3ProductStatus {
    pub const fn is_product_launchable(self) -> bool {
        true
    }

    /// The board-typed shared-console rollback room (`lgemu_arcade::room_rollback`, signed room
    /// identity `langame.netplay.cps3.input-rollback.v1`) admits the same exact no-CD board media
    /// as local launch. Like local launch, it does not certify the qualification gates above.
    pub const fn is_link_launchable(self) -> bool {
        true
    }

    pub const fn missing_gates(self) -> &'static [Cps3IntegrationGate] {
        match self {
            Self::LocalProductAllowed { missing_gates } => missing_gates,
        }
    }
}

/// Local launch and the rollback room are authorized; the outstanding evidence list stays open.
pub const fn cps3_product_status() -> Cps3ProductStatus {
    Cps3ProductStatus::LocalProductAllowed {
        missing_gates: &CPS3_REQUIRED_PRODUCT_GATES,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_and_room_launch_authorization_does_not_certify_compatibility() {
        let status = cps3_product_status();

        assert!(status.is_product_launchable());
        assert!(status.is_link_launchable());
        assert_eq!(status.missing_gates(), CPS3_REQUIRED_PRODUCT_GATES);
        assert_eq!(CPS3_REQUIRED_PRODUCT_GATES.len(), 8);
        assert_eq!(CPS3_CORE_EVIDENCE_ASSESSMENTS.len(), 8);
        assert!(
            CPS3_CORE_EVIDENCE_ASSESSMENTS
                .iter()
                .all(|assessment| !assessment.satisfies_product_registration())
        );
        assert_eq!(
            CPS3_CORE_EVIDENCE_ASSESSMENTS[3].blocker,
            Some(Cps3CoreEvidenceBlocker::ResearchCompositeFramebufferNotProductQualified)
        );
        assert_eq!(
            CPS3_CORE_EVIDENCE_ASSESSMENTS.map(|assessment| assessment.blocker),
            [
                Some(Cps3CoreEvidenceBlocker::EncryptedOpcodeProductEvidenceUnavailable),
                Some(Cps3CoreEvidenceBlocker::EncryptedOpcodeProductEvidenceUnavailable),
                Some(Cps3CoreEvidenceBlocker::MainCpuInstructionAndExceptionCoverageIncomplete),
                Some(Cps3CoreEvidenceBlocker::ResearchCompositeFramebufferNotProductQualified),
                Some(Cps3CoreEvidenceBlocker::ResearchAudioPathNotProductQualified),
                Some(Cps3CoreEvidenceBlocker::ResearchAudioPathNotProductQualified),
                Some(Cps3CoreEvidenceBlocker::ResearchAudioOutputNotProductQualified),
                None,
            ]
        );
    }

    #[test]
    fn cps3_product_gates_are_isomorphic_to_cps2_gate_shape() {
        // Same eight named product gates as CPS-2 (board-specific evidence still required).
        assert_eq!(
            CPS3_REQUIRED_PRODUCT_GATES.map(|gate| format!("{gate:?}")),
            [
                "SourceAndLicenseReview".to_owned(),
                "ApprovedContentManifest".to_owned(),
                "IndependentMediaFixtures".to_owned(),
                "CpuVideoAudioLifecycle".to_owned(),
                "StateAndDeterminism".to_owned(),
                "LocalLaunchAuthorization".to_owned(),
                "BoardAwareRoomIdentity".to_owned(),
                "LocalAndLinkedEvidence".to_owned(),
            ]
        );
    }
}
