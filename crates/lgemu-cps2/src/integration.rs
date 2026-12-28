//! Local launch authorization and independent CPS-2 compatibility / LINK evidence.

pub const CPS2_CORE_EVIDENCE_CONTRACT_ID: &str = "langameos.cps2.core-evidence.v1";

/// Evidence required for full-board product qualification, beyond the currently
/// registered local media route. Every item requires independent board evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2IntegrationGate {
    SourceAndLicenseReview,
    /// Requires reviewed set/region records. The candidate manifest type and
    /// synthetic parser fixtures do not satisfy this product gate by themselves.
    ApprovedContentManifest,
    IndependentMediaFixtures,
    CpuVideoAudioLifecycle,
    StateAndDeterminism,
    LocalLaunchAuthorization,
    BoardAwareRoomIdentity,
    LocalAndLinkedEvidence,
}

pub const CPS2_REQUIRED_PRODUCT_GATES: [Cps2IntegrationGate; 8] = [
    Cps2IntegrationGate::SourceAndLicenseReview,
    Cps2IntegrationGate::ApprovedContentManifest,
    Cps2IntegrationGate::IndependentMediaFixtures,
    Cps2IntegrationGate::CpuVideoAudioLifecycle,
    Cps2IntegrationGate::StateAndDeterminism,
    Cps2IntegrationGate::LocalLaunchAuthorization,
    Cps2IntegrationGate::BoardAwareRoomIdentity,
    Cps2IntegrationGate::LocalAndLinkedEvidence,
];

/// Core-local evidence tracked separately from product integration. A
/// research fixture can exercise a boundary without satisfying the product
/// gate for reviewed implementations and board evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2CoreEvidenceGate {
    OpcodeDataDualView,
    EncryptedOpcodePreparation,
    CompleteMainCpuLifecycle,
    BoardVideoRenderer,
    QSoundHleSynthesis,
    QSoundSamplePlayback,
    QSoundMixOutput,
    VersionedCombinedDeterministicState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2CoreEvidenceStatus {
    /// Exercised only by self-authored plaintext fixtures. This is useful
    /// regression evidence but is never product evidence.
    SelfAuthoredFixtureOnly,
    /// A narrowly licensed implementation exists, but its source-matrix row
    /// is not product approved and no board-level compatibility evidence has
    /// been accepted.
    LicensedResearchImplementation,
    MissingReviewedImplementation,
    /// Reserved for a future atomic migration that carries reviewed
    /// implementation provenance and board-level evidence.
    ReviewedProductEvidence,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2CoreEvidenceBlocker {
    EncryptedOpcodeProductEvidenceUnavailable,
    MainCpuInstructionAndExceptionCoverageIncomplete,
    ResearchFramebufferNotProductQualified,
    QSoundResearchPathNotProductQualified,
    QSoundRuntimeWaveformEvidenceUnavailable,
    StateCompatibilityEvidenceUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps2CoreEvidenceAssessment {
    pub gate: Cps2CoreEvidenceGate,
    pub status: Cps2CoreEvidenceStatus,
    pub blocker: Option<Cps2CoreEvidenceBlocker>,
}

impl Cps2CoreEvidenceAssessment {
    /// Only reviewed product evidence satisfies full-board qualification.
    /// Current local launch authorization does not certify this evidence gate.
    pub const fn satisfies_product_registration(self) -> bool {
        matches!(self.status, Cps2CoreEvidenceStatus::ReviewedProductEvidence)
    }
}

pub const CPS2_CORE_EVIDENCE_ASSESSMENTS: [Cps2CoreEvidenceAssessment; 8] = [
    Cps2CoreEvidenceAssessment {
        gate: Cps2CoreEvidenceGate::OpcodeDataDualView,
        status: Cps2CoreEvidenceStatus::LicensedResearchImplementation,
        blocker: Some(Cps2CoreEvidenceBlocker::EncryptedOpcodeProductEvidenceUnavailable),
    },
    Cps2CoreEvidenceAssessment {
        gate: Cps2CoreEvidenceGate::EncryptedOpcodePreparation,
        status: Cps2CoreEvidenceStatus::LicensedResearchImplementation,
        blocker: Some(Cps2CoreEvidenceBlocker::EncryptedOpcodeProductEvidenceUnavailable),
    },
    Cps2CoreEvidenceAssessment {
        gate: Cps2CoreEvidenceGate::CompleteMainCpuLifecycle,
        status: Cps2CoreEvidenceStatus::MissingReviewedImplementation,
        blocker: Some(Cps2CoreEvidenceBlocker::MainCpuInstructionAndExceptionCoverageIncomplete),
    },
    Cps2CoreEvidenceAssessment {
        gate: Cps2CoreEvidenceGate::BoardVideoRenderer,
        status: Cps2CoreEvidenceStatus::LicensedResearchImplementation,
        blocker: Some(Cps2CoreEvidenceBlocker::ResearchFramebufferNotProductQualified),
    },
    Cps2CoreEvidenceAssessment {
        gate: Cps2CoreEvidenceGate::QSoundHleSynthesis,
        status: Cps2CoreEvidenceStatus::LicensedResearchImplementation,
        blocker: Some(Cps2CoreEvidenceBlocker::QSoundResearchPathNotProductQualified),
    },
    Cps2CoreEvidenceAssessment {
        gate: Cps2CoreEvidenceGate::QSoundSamplePlayback,
        status: Cps2CoreEvidenceStatus::LicensedResearchImplementation,
        blocker: Some(Cps2CoreEvidenceBlocker::QSoundResearchPathNotProductQualified),
    },
    Cps2CoreEvidenceAssessment {
        gate: Cps2CoreEvidenceGate::QSoundMixOutput,
        status: Cps2CoreEvidenceStatus::LicensedResearchImplementation,
        blocker: Some(Cps2CoreEvidenceBlocker::QSoundRuntimeWaveformEvidenceUnavailable),
    },
    Cps2CoreEvidenceAssessment {
        gate: Cps2CoreEvidenceGate::VersionedCombinedDeterministicState,
        status: Cps2CoreEvidenceStatus::SelfAuthoredFixtureOnly,
        blocker: Some(Cps2CoreEvidenceBlocker::StateCompatibilityEvidenceUnavailable),
    },
];

/// Local execution is registered for exact board media; compatibility and LINK remain separate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2ProductStatus {
    LocalProductAllowed {
        missing_gates: &'static [Cps2IntegrationGate],
    },
}

impl Cps2ProductStatus {
    pub const fn is_product_launchable(self) -> bool {
        true
    }

    /// The board-typed shared-console rollback room (`lgemu_arcade::room_rollback`, signed room
    /// identity `langame.netplay.cps2.input-rollback.v1`) admits the same exact board media as
    /// local launch. Like local launch, it does not certify the qualification gates below.
    pub const fn is_link_launchable(self) -> bool {
        true
    }

    pub const fn missing_gates(self) -> &'static [Cps2IntegrationGate] {
        match self {
            Self::LocalProductAllowed { missing_gates } => missing_gates,
        }
    }
}

/// Local launch matches the registered Arcade runtime. Missing gates describe qualification
/// evidence, not a missing implementation of the existing local authorization route.
pub const fn cps2_product_status() -> Cps2ProductStatus {
    Cps2ProductStatus::LocalProductAllowed {
        missing_gates: &CPS2_REQUIRED_PRODUCT_GATES,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_and_room_launch_do_not_certify_compatibility() {
        let status = cps2_product_status();

        assert!(status.is_product_launchable());
        assert!(status.is_link_launchable());
        assert_eq!(status.missing_gates(), CPS2_REQUIRED_PRODUCT_GATES);
        assert!(
            CPS2_CORE_EVIDENCE_ASSESSMENTS
                .iter()
                .all(|assessment| !assessment.satisfies_product_registration())
        );
        assert_eq!(
            CPS2_CORE_EVIDENCE_ASSESSMENTS[0].status,
            Cps2CoreEvidenceStatus::LicensedResearchImplementation
        );
        assert_eq!(
            CPS2_CORE_EVIDENCE_ASSESSMENTS[3].blocker,
            Some(Cps2CoreEvidenceBlocker::ResearchFramebufferNotProductQualified)
        );
        assert_eq!(
            CPS2_CORE_EVIDENCE_ASSESSMENTS.map(|assessment| assessment.blocker),
            [
                Some(Cps2CoreEvidenceBlocker::EncryptedOpcodeProductEvidenceUnavailable),
                Some(Cps2CoreEvidenceBlocker::EncryptedOpcodeProductEvidenceUnavailable),
                Some(Cps2CoreEvidenceBlocker::MainCpuInstructionAndExceptionCoverageIncomplete),
                Some(Cps2CoreEvidenceBlocker::ResearchFramebufferNotProductQualified),
                Some(Cps2CoreEvidenceBlocker::QSoundResearchPathNotProductQualified),
                Some(Cps2CoreEvidenceBlocker::QSoundResearchPathNotProductQualified),
                Some(Cps2CoreEvidenceBlocker::QSoundRuntimeWaveformEvidenceUnavailable),
                Some(Cps2CoreEvidenceBlocker::StateCompatibilityEvidenceUnavailable),
            ]
        );
    }
}
