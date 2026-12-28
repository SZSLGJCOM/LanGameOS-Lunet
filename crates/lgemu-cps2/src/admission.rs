//! CPS-2 content admission decisions.
//!
//! A bounded ZIP may now enter the candidate parser only with an explicit
//! [`crate::Cps2ContentManifest`]. Loose files and separately supplied
//! compatibility material remain blocked before read.

use crate::regions::Cps2ProgramProtection;

/// Stable decision boundary between CPS-2 physical media and the research
/// execution probe. This is deliberately separate from candidate-media
/// admission: a verified archive can still have no executable opcode path.
pub const CPS2_EXECUTION_ADMISSION_CONTRACT_ID: &str = "langameos.cps2.execution-admission.v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2ContentArtifactKind {
    Archive,
    LooseRomCollection,
    CompatibilityMaterial,
}

impl Cps2ContentArtifactKind {
    pub const ALL: [Self; 3] = [
        Self::Archive,
        Self::LooseRomCollection,
        Self::CompatibilityMaterial,
    ];
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2ContentAdmissionBlockReason {
    LooseRomCollectionHasNoMediaContract,
    ExternalCompatibilityMaterialHasNoAdmissionPath,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2ContentAdmissionState {
    /// Archive bytes are not admitted by probing. A caller must supply the
    /// selected set, exact byte length and whole-archive SHA-256 first.
    ExplicitManifestRequired { artifact: Cps2ContentArtifactKind },
    BlockedBeforeRead {
        artifact: Cps2ContentArtifactKind,
        reason: Cps2ContentAdmissionBlockReason,
    },
}

/// Execution eligibility after a region manifest has declared its program
/// protection mode.
///
/// `PlaintextFixtureProbeOnly` is intentionally not a product-launch state:
/// it permits only the bounded self-authored fixture probe. Encrypted programs
/// may cross the explicit-key preparation boundary, but this does not grant a
/// product launch, compatibility, or playability claim.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps2ExecutionAdmissionState {
    PlaintextFixtureProbeOnly {
        program_protection: Cps2ProgramProtection,
    },
    EncryptedOpcodePreparationAvailable {
        program_protection: Cps2ProgramProtection,
    },
}

impl Cps2ExecutionAdmissionState {
    pub const fn program_protection(self) -> Cps2ProgramProtection {
        match self {
            Self::PlaintextFixtureProbeOnly { program_protection }
            | Self::EncryptedOpcodePreparationAvailable { program_protection } => {
                program_protection
            }
        }
    }

    pub const fn permits_plaintext_fixture_probe(self) -> bool {
        matches!(self, Self::PlaintextFixtureProbeOnly { .. })
    }

    pub const fn permits_encrypted_opcode_preparation(self) -> bool {
        matches!(self, Self::EncryptedOpcodePreparationAvailable { .. })
    }

    pub const fn is_terminal(self) -> bool {
        false
    }
}

impl Cps2ContentAdmissionState {
    pub const fn artifact(self) -> Cps2ContentArtifactKind {
        match self {
            Self::ExplicitManifestRequired { artifact }
            | Self::BlockedBeforeRead { artifact, .. } => artifact,
        }
    }

    pub const fn block_reason(self) -> Option<Cps2ContentAdmissionBlockReason> {
        match self {
            Self::ExplicitManifestRequired { .. } => None,
            Self::BlockedBeforeRead { reason, .. } => Some(reason),
        }
    }

    pub const fn requires_explicit_manifest(self) -> bool {
        matches!(self, Self::ExplicitManifestRequired { .. })
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::BlockedBeforeRead { .. })
    }
}

pub const fn assess_content_admission(
    artifact: Cps2ContentArtifactKind,
) -> Cps2ContentAdmissionState {
    match artifact {
        Cps2ContentArtifactKind::Archive => {
            Cps2ContentAdmissionState::ExplicitManifestRequired { artifact }
        }
        Cps2ContentArtifactKind::LooseRomCollection => {
            Cps2ContentAdmissionState::BlockedBeforeRead {
                artifact,
                reason: Cps2ContentAdmissionBlockReason::LooseRomCollectionHasNoMediaContract,
            }
        }
        Cps2ContentArtifactKind::CompatibilityMaterial => {
            Cps2ContentAdmissionState::BlockedBeforeRead {
                artifact,
                reason:
                    Cps2ContentAdmissionBlockReason::ExternalCompatibilityMaterialHasNoAdmissionPath,
            }
        }
    }
}

/// Returns the current research-only opcode-preparation decision.
///
/// A preparation-capable encrypted path remains distinct from product
/// registration: all board, compatibility, runtime and evidence gates stay
/// closed until separately completed.
pub const fn assess_execution_admission(
    program_protection: Cps2ProgramProtection,
) -> Cps2ExecutionAdmissionState {
    match program_protection {
        Cps2ProgramProtection::PlaintextOpcodes => {
            Cps2ExecutionAdmissionState::PlaintextFixtureProbeOnly { program_protection }
        }
        Cps2ProgramProtection::EncryptedOpcodes => {
            Cps2ExecutionAdmissionState::EncryptedOpcodePreparationAvailable { program_protection }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_require_identity_before_candidate_parsing() {
        let state = assess_content_admission(Cps2ContentArtifactKind::Archive);
        assert!(state.requires_explicit_manifest());
        assert!(!state.is_terminal());
        assert_eq!(state.block_reason(), None);
    }

    #[test]
    fn loose_and_external_compatibility_material_remain_terminal() {
        assert_eq!(
            assess_content_admission(Cps2ContentArtifactKind::LooseRomCollection).block_reason(),
            Some(Cps2ContentAdmissionBlockReason::LooseRomCollectionHasNoMediaContract)
        );
        assert_eq!(
            assess_content_admission(Cps2ContentArtifactKind::CompatibilityMaterial).block_reason(),
            Some(Cps2ContentAdmissionBlockReason::ExternalCompatibilityMaterialHasNoAdmissionPath)
        );
    }

    #[test]
    fn encrypted_programs_require_explicit_opcode_preparation() {
        let state = assess_execution_admission(Cps2ProgramProtection::EncryptedOpcodes);

        assert!(!state.is_terminal());
        assert!(state.permits_encrypted_opcode_preparation());
        assert!(!state.permits_plaintext_fixture_probe());
    }

    #[test]
    fn plaintext_is_limited_to_the_research_fixture_probe() {
        let state = assess_execution_admission(Cps2ProgramProtection::PlaintextOpcodes);

        assert!(!state.is_terminal());
        assert!(state.permits_plaintext_fixture_probe());
        assert!(!state.permits_encrypted_opcode_preparation());
    }
}
