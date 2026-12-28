//! Shared development-acceptance vocabulary for LanGame emulator cores.
//!
//! This crate describes evidence collected while developing a core. It is not
//! a product-launch policy: ROM importers and native launchers
//! must decide whether self-provided media can run from their own strict media,
//! firmware, profile, and path checks. A failed or missing oracle comparison
//! creates engineering work; it never turns a valid player ROM into a blocked
//! launch solely because the comparison has not been completed.

use std::fmt;

pub mod completed_frame_sequence;

pub const ROM_DEVELOPMENT_ACCEPTANCE_SCHEMA: &str = "langame.emulator-development-acceptance.v1";

/// Highest completed development-acceptance boundary for one exact media and
/// core/profile combination.
///
/// The ordered values are engineering claims, not product permissions. A
/// caller must bind each record to the actual media identity, core revision,
/// input trace, and semantic checkpoints outside this pure vocabulary crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RomDevelopmentStatus {
    /// No reviewed development evidence is registered yet.
    Unreviewed,
    /// The development case has a reproducible media identity.
    MediaIdentified,
    /// The core has produced a bounded, real boot observation for the case.
    BootObserved,
    /// Video, audio, input, state replay, and stability have been exercised.
    GameplayVerified,
    /// Semantic checkpoints are equivalent to, or demonstrably better than,
    /// the selected external black-box oracle.
    OracleEquivalentOrBetter,
    /// The current release candidate has been reviewed against its declared
    /// engineering surface.
    ReleaseReviewed,
}

impl RomDevelopmentStatus {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Unreviewed => "unreviewed",
            Self::MediaIdentified => "media_identified",
            Self::BootObserved => "boot_observed",
            Self::GameplayVerified => "gameplay_verified",
            Self::OracleEquivalentOrBetter => "oracle_equivalent_or_better",
            Self::ReleaseReviewed => "release_reviewed",
        }
    }

    pub const fn rank(self) -> u8 {
        match self {
            Self::Unreviewed => 0,
            Self::MediaIdentified => 1,
            Self::BootObserved => 2,
            Self::GameplayVerified => 3,
            Self::OracleEquivalentOrBetter => 4,
            Self::ReleaseReviewed => 5,
        }
    }

    pub const fn supports(self, required: Self) -> bool {
        self.rank() >= required.rank()
    }
}

/// Runtime fact observed for one development case.
///
/// This is independent from [`RomDevelopmentStatus`]. A title reaching one
/// frame, a menu, or an in-game screen never automatically raises its
/// development acceptance status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RomExecutionStage {
    NotRun,
    Load,
    Boot,
    FirstFrame,
    Menu,
    InGame,
    PlayableVerified,
    Complete,
}

impl RomExecutionStage {
    pub const fn code(self) -> &'static str {
        match self {
            Self::NotRun => "not_run",
            Self::Load => "load",
            Self::Boot => "boot",
            Self::FirstFrame => "first_frame",
            Self::Menu => "menu",
            Self::InGame => "in_game",
            Self::PlayableVerified => "playable_verified",
            Self::Complete => "complete",
        }
    }
}

/// Evidence dimensions required before LanGame engineers can claim a core
/// matches or exceeds an external emulator for a development case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RomEvidenceDimension {
    MediaIdentity,
    LocalRuntime,
    Video,
    Audio,
    Input,
    SaveReplay,
    Stability,
    OracleCheckpoint,
    Release,
}

impl RomEvidenceDimension {
    pub const fn code(self) -> &'static str {
        match self {
            Self::MediaIdentity => "media_identity",
            Self::LocalRuntime => "local_runtime",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Input => "input",
            Self::SaveReplay => "save_replay",
            Self::Stability => "stability",
            Self::OracleCheckpoint => "oracle_checkpoint",
            Self::Release => "release",
        }
    }
}

/// Result of a semantic black-box checkpoint comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OracleComparison {
    Equivalent,
    Better,
}

impl OracleComparison {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Equivalent => "equivalent",
            Self::Better => "better",
        }
    }
}

/// One reviewed development-evidence record.
///
/// `source` identifies the repository-side method or specification. Raw
/// MAME/FBNeo/RetroArch outputs stay outside the repository; this record is
/// only the controlled reference to the accepted observation method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RomDevelopmentEvidence {
    id: &'static str,
    supports: RomDevelopmentStatus,
    dimension: RomEvidenceDimension,
    source: &'static str,
    oracle_comparison: Option<OracleComparison>,
}

impl RomDevelopmentEvidence {
    pub const fn new(
        id: &'static str,
        supports: RomDevelopmentStatus,
        dimension: RomEvidenceDimension,
        source: &'static str,
    ) -> Self {
        Self {
            id,
            supports,
            dimension,
            source,
            oracle_comparison: None,
        }
    }

    pub const fn with_oracle_comparison(mut self, comparison: OracleComparison) -> Self {
        self.oracle_comparison = Some(comparison);
        self
    }

    pub const fn id(self) -> &'static str {
        self.id
    }

    pub const fn supports(self) -> RomDevelopmentStatus {
        self.supports
    }

    pub const fn dimension(self) -> RomEvidenceDimension {
        self.dimension
    }

    pub const fn source(self) -> &'static str {
        self.source
    }

    pub const fn oracle_comparison(self) -> Option<OracleComparison> {
        self.oracle_comparison
    }
}

/// Stable cause for a malformed development-evidence registry entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RomDevelopmentEvidenceError {
    EmptyEvidence,
    EmptyEvidenceId,
    EmptyEvidenceSource {
        id: &'static str,
    },
    DuplicateEvidenceId {
        id: &'static str,
    },
    EvidenceExceedsStatus {
        id: &'static str,
        evidence: RomDevelopmentStatus,
        highest: RomDevelopmentStatus,
    },
    MissingHighestStatusEvidence {
        highest: RomDevelopmentStatus,
    },
    MissingRequiredDimension {
        highest: RomDevelopmentStatus,
        dimension: RomEvidenceDimension,
    },
    OracleComparisonOnNonCheckpoint {
        id: &'static str,
    },
    OracleComparisonBeforeOracleStatus {
        id: &'static str,
        evidence: RomDevelopmentStatus,
    },
    MissingOracleEquivalence {
        highest: RomDevelopmentStatus,
    },
}

impl RomDevelopmentEvidenceError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::EmptyEvidence => "ROM_DEVELOPMENT_EVIDENCE_EMPTY",
            Self::EmptyEvidenceId => "ROM_DEVELOPMENT_EVIDENCE_ID_EMPTY",
            Self::EmptyEvidenceSource { .. } => "ROM_DEVELOPMENT_EVIDENCE_SOURCE_EMPTY",
            Self::DuplicateEvidenceId { .. } => "ROM_DEVELOPMENT_EVIDENCE_ID_DUPLICATE",
            Self::EvidenceExceedsStatus { .. } => "ROM_DEVELOPMENT_EVIDENCE_EXCEEDS_STATUS",
            Self::MissingHighestStatusEvidence { .. } => {
                "ROM_DEVELOPMENT_HIGHEST_STATUS_EVIDENCE_MISSING"
            }
            Self::MissingRequiredDimension { .. } => "ROM_DEVELOPMENT_REQUIRED_DIMENSION_MISSING",
            Self::OracleComparisonOnNonCheckpoint { .. } => {
                "ROM_DEVELOPMENT_ORACLE_COMPARISON_DIMENSION_INVALID"
            }
            Self::OracleComparisonBeforeOracleStatus { .. } => {
                "ROM_DEVELOPMENT_ORACLE_COMPARISON_STATUS_INVALID"
            }
            Self::MissingOracleEquivalence { .. } => "ROM_DEVELOPMENT_ORACLE_EQUIVALENCE_MISSING",
        }
    }
}

impl fmt::Display for RomDevelopmentEvidenceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyEvidence => write!(formatter, "{}: evidence is empty", self.code()),
            Self::EmptyEvidenceId => write!(formatter, "{}: evidence id is empty", self.code()),
            Self::EmptyEvidenceSource { id } => {
                write!(formatter, "{}: evidence {id} has no source", self.code())
            }
            Self::DuplicateEvidenceId { id } => {
                write!(formatter, "{}: duplicate evidence id {id}", self.code())
            }
            Self::EvidenceExceedsStatus {
                id,
                evidence,
                highest,
            } => write!(
                formatter,
                "{}: evidence {id} supports {} above {}",
                self.code(),
                evidence.code(),
                highest.code()
            ),
            Self::MissingHighestStatusEvidence { highest } => write!(
                formatter,
                "{}: no evidence supports {}",
                self.code(),
                highest.code()
            ),
            Self::MissingRequiredDimension { highest, dimension } => write!(
                formatter,
                "{}: {} requires {} evidence",
                self.code(),
                highest.code(),
                dimension.code()
            ),
            Self::OracleComparisonOnNonCheckpoint { id } => write!(
                formatter,
                "{}: evidence {id} records an oracle comparison outside an oracle checkpoint",
                self.code()
            ),
            Self::OracleComparisonBeforeOracleStatus { id, evidence } => write!(
                formatter,
                "{}: oracle checkpoint {id} is recorded at {} instead of oracle_equivalent_or_better",
                self.code(),
                evidence.code()
            ),
            Self::MissingOracleEquivalence { highest } => write!(
                formatter,
                "{}: {} requires an equivalent-or-better oracle checkpoint",
                self.code(),
                highest.code()
            ),
        }
    }
}

impl std::error::Error for RomDevelopmentEvidenceError {}

/// Validates an engineering record without making any product-launch decision.
pub fn validate_rom_development_evidence(
    highest: RomDevelopmentStatus,
    evidence: &[RomDevelopmentEvidence],
) -> Result<(), RomDevelopmentEvidenceError> {
    if highest == RomDevelopmentStatus::Unreviewed {
        if evidence.is_empty() {
            return Ok(());
        }
    } else if evidence.is_empty() {
        return Err(RomDevelopmentEvidenceError::EmptyEvidence);
    }

    for (index, item) in evidence.iter().enumerate() {
        if item.id.is_empty() {
            return Err(RomDevelopmentEvidenceError::EmptyEvidenceId);
        }
        if item.source.is_empty() {
            return Err(RomDevelopmentEvidenceError::EmptyEvidenceSource { id: item.id });
        }
        if item.oracle_comparison.is_some()
            && item.dimension != RomEvidenceDimension::OracleCheckpoint
        {
            return Err(
                RomDevelopmentEvidenceError::OracleComparisonOnNonCheckpoint { id: item.id },
            );
        }
        if item.oracle_comparison.is_some()
            && !item
                .supports
                .supports(RomDevelopmentStatus::OracleEquivalentOrBetter)
        {
            return Err(
                RomDevelopmentEvidenceError::OracleComparisonBeforeOracleStatus {
                    id: item.id,
                    evidence: item.supports,
                },
            );
        }
        if !highest.supports(item.supports) {
            return Err(RomDevelopmentEvidenceError::EvidenceExceedsStatus {
                id: item.id,
                evidence: item.supports,
                highest,
            });
        }
        if evidence[..index]
            .iter()
            .any(|previous| previous.id == item.id)
        {
            return Err(RomDevelopmentEvidenceError::DuplicateEvidenceId { id: item.id });
        }
    }

    if highest == RomDevelopmentStatus::Unreviewed {
        return Ok(());
    }
    if !evidence.iter().any(|item| item.supports == highest) {
        return Err(RomDevelopmentEvidenceError::MissingHighestStatusEvidence { highest });
    }
    for dimension in required_dimensions(highest) {
        if !evidence.iter().any(|item| item.dimension == *dimension) {
            return Err(RomDevelopmentEvidenceError::MissingRequiredDimension {
                highest,
                dimension: *dimension,
            });
        }
    }
    if highest.supports(RomDevelopmentStatus::OracleEquivalentOrBetter)
        && !evidence.iter().any(|item| {
            item.dimension == RomEvidenceDimension::OracleCheckpoint
                && item
                    .supports
                    .supports(RomDevelopmentStatus::OracleEquivalentOrBetter)
                && item.oracle_comparison.is_some()
        })
    {
        return Err(RomDevelopmentEvidenceError::MissingOracleEquivalence { highest });
    }
    Ok(())
}

fn required_dimensions(highest: RomDevelopmentStatus) -> &'static [RomEvidenceDimension] {
    const MEDIA_IDENTIFIED: &[RomEvidenceDimension] = &[RomEvidenceDimension::MediaIdentity];
    const BOOT_OBSERVED: &[RomEvidenceDimension] = &[
        RomEvidenceDimension::MediaIdentity,
        RomEvidenceDimension::LocalRuntime,
    ];
    const GAMEPLAY_VERIFIED: &[RomEvidenceDimension] = &[
        RomEvidenceDimension::MediaIdentity,
        RomEvidenceDimension::LocalRuntime,
        RomEvidenceDimension::Video,
        RomEvidenceDimension::Audio,
        RomEvidenceDimension::Input,
        RomEvidenceDimension::SaveReplay,
        RomEvidenceDimension::Stability,
    ];
    const ORACLE_EQUIVALENT_OR_BETTER: &[RomEvidenceDimension] = &[
        RomEvidenceDimension::MediaIdentity,
        RomEvidenceDimension::LocalRuntime,
        RomEvidenceDimension::Video,
        RomEvidenceDimension::Audio,
        RomEvidenceDimension::Input,
        RomEvidenceDimension::SaveReplay,
        RomEvidenceDimension::Stability,
        RomEvidenceDimension::OracleCheckpoint,
    ];
    const RELEASE_REVIEWED: &[RomEvidenceDimension] = &[
        RomEvidenceDimension::MediaIdentity,
        RomEvidenceDimension::LocalRuntime,
        RomEvidenceDimension::Video,
        RomEvidenceDimension::Audio,
        RomEvidenceDimension::Input,
        RomEvidenceDimension::SaveReplay,
        RomEvidenceDimension::Stability,
        RomEvidenceDimension::OracleCheckpoint,
        RomEvidenceDimension::Release,
    ];

    match highest {
        RomDevelopmentStatus::Unreviewed => &[],
        RomDevelopmentStatus::MediaIdentified => MEDIA_IDENTIFIED,
        RomDevelopmentStatus::BootObserved => BOOT_OBSERVED,
        RomDevelopmentStatus::GameplayVerified => GAMEPLAY_VERIFIED,
        RomDevelopmentStatus::OracleEquivalentOrBetter => ORACLE_EQUIVALENT_OR_BETTER,
        RomDevelopmentStatus::ReleaseReviewed => RELEASE_REVIEWED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEDIA: RomDevelopmentEvidence = RomDevelopmentEvidence::new(
        "media",
        RomDevelopmentStatus::MediaIdentified,
        RomEvidenceDimension::MediaIdentity,
        "media.rs",
    );
    const BOOT: RomDevelopmentEvidence = RomDevelopmentEvidence::new(
        "boot",
        RomDevelopmentStatus::BootObserved,
        RomEvidenceDimension::LocalRuntime,
        "boot.rs",
    );
    const GAMEPLAY: [RomDevelopmentEvidence; 5] = [
        RomDevelopmentEvidence::new(
            "video",
            RomDevelopmentStatus::GameplayVerified,
            RomEvidenceDimension::Video,
            "video.rs",
        ),
        RomDevelopmentEvidence::new(
            "audio",
            RomDevelopmentStatus::GameplayVerified,
            RomEvidenceDimension::Audio,
            "audio.rs",
        ),
        RomDevelopmentEvidence::new(
            "input",
            RomDevelopmentStatus::GameplayVerified,
            RomEvidenceDimension::Input,
            "input.rs",
        ),
        RomDevelopmentEvidence::new(
            "save",
            RomDevelopmentStatus::GameplayVerified,
            RomEvidenceDimension::SaveReplay,
            "save.rs",
        ),
        RomDevelopmentEvidence::new(
            "stability",
            RomDevelopmentStatus::GameplayVerified,
            RomEvidenceDimension::Stability,
            "stability.rs",
        ),
    ];

    #[test]
    fn execution_stage_never_becomes_a_development_claim() {
        assert_eq!(RomExecutionStage::InGame.code(), "in_game");
        assert!(
            !RomDevelopmentStatus::BootObserved
                .supports(RomDevelopmentStatus::OracleEquivalentOrBetter)
        );
    }

    #[test]
    fn unreviewed_case_is_valid_without_evidence() {
        validate_rom_development_evidence(RomDevelopmentStatus::Unreviewed, &[]).unwrap();
    }

    #[test]
    fn boot_observation_requires_media_and_runtime_evidence() {
        validate_rom_development_evidence(RomDevelopmentStatus::BootObserved, &[MEDIA, BOOT])
            .unwrap();
        let error = validate_rom_development_evidence(RomDevelopmentStatus::BootObserved, &[MEDIA])
            .unwrap_err();
        assert_eq!(
            error.code(),
            "ROM_DEVELOPMENT_HIGHEST_STATUS_EVIDENCE_MISSING"
        );
    }

    #[test]
    fn oracle_completion_requires_equivalent_or_better_checkpoint() {
        let oracle = RomDevelopmentEvidence::new(
            "oracle",
            RomDevelopmentStatus::OracleEquivalentOrBetter,
            RomEvidenceDimension::OracleCheckpoint,
            "oracle.rs",
        )
        .with_oracle_comparison(OracleComparison::Equivalent);
        let evidence = [
            MEDIA,
            BOOT,
            GAMEPLAY[0],
            GAMEPLAY[1],
            GAMEPLAY[2],
            GAMEPLAY[3],
            GAMEPLAY[4],
            oracle,
        ];
        validate_rom_development_evidence(
            RomDevelopmentStatus::OracleEquivalentOrBetter,
            &evidence,
        )
        .unwrap();

        let incomplete_oracle = RomDevelopmentEvidence::new(
            "oracle",
            RomDevelopmentStatus::OracleEquivalentOrBetter,
            RomEvidenceDimension::OracleCheckpoint,
            "oracle.rs",
        );
        let error = validate_rom_development_evidence(
            RomDevelopmentStatus::OracleEquivalentOrBetter,
            &[
                MEDIA,
                BOOT,
                GAMEPLAY[0],
                GAMEPLAY[1],
                GAMEPLAY[2],
                GAMEPLAY[3],
                GAMEPLAY[4],
                incomplete_oracle,
            ],
        )
        .unwrap_err();
        assert_eq!(error.code(), "ROM_DEVELOPMENT_ORACLE_EQUIVALENCE_MISSING");

        let backdated_oracle = RomDevelopmentEvidence::new(
            "backdated-oracle",
            RomDevelopmentStatus::GameplayVerified,
            RomEvidenceDimension::OracleCheckpoint,
            "oracle.rs",
        )
        .with_oracle_comparison(OracleComparison::Equivalent);
        let error = validate_rom_development_evidence(
            RomDevelopmentStatus::OracleEquivalentOrBetter,
            &[
                MEDIA,
                BOOT,
                GAMEPLAY[0],
                GAMEPLAY[1],
                GAMEPLAY[2],
                GAMEPLAY[3],
                GAMEPLAY[4],
                backdated_oracle,
            ],
        )
        .unwrap_err();
        assert_eq!(
            error.code(),
            "ROM_DEVELOPMENT_ORACLE_COMPARISON_STATUS_INVALID"
        );
    }

    #[test]
    fn evidence_rows_reject_duplicate_or_unreviewed_promotion() {
        let duplicate = validate_rom_development_evidence(
            RomDevelopmentStatus::MediaIdentified,
            &[
                MEDIA,
                RomDevelopmentEvidence::new(
                    "media",
                    RomDevelopmentStatus::MediaIdentified,
                    RomEvidenceDimension::MediaIdentity,
                    "other.rs",
                ),
            ],
        )
        .unwrap_err();
        assert_eq!(duplicate.code(), "ROM_DEVELOPMENT_EVIDENCE_ID_DUPLICATE");

        let promotion =
            validate_rom_development_evidence(RomDevelopmentStatus::MediaIdentified, &[BOOT])
                .unwrap_err();
        assert_eq!(promotion.code(), "ROM_DEVELOPMENT_EVIDENCE_EXCEEDS_STATUS");
    }
}
