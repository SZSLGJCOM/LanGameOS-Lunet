//! Non-launchable board identities under clean-room research.
//!
//! Research descriptors are intentionally separate from [`crate::ArcadeBoardId`].
//! Adding a candidate here must not make an archive importable, a board
//! launchable, or a room eligible for LINK.

mod boards;

pub use boards::{
    CAVE_RESEARCH_CATALOG_ENTRY, CAVE_RESEARCH_DESCRIPTOR, TAITO_F3_RESEARCH_CATALOG_ENTRY,
    TAITO_F3_RESEARCH_DESCRIPTOR, TOAPLAN2_RESEARCH_CATALOG_ENTRY, TOAPLAN2_RESEARCH_DESCRIPTOR,
};

/// A board candidate tracked by Arcade research but not registered for product
/// media or runtime dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArcadeResearchBoardId {
    KonamiTmnt,
    Cave,
    TaitoF3,
    Toaplan2,
}

impl ArcadeResearchBoardId {
    pub const ALL: [Self; 4] = [Self::KonamiTmnt, Self::Cave, Self::TaitoF3, Self::Toaplan2];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::KonamiTmnt => "konami_tmnt",
            Self::Cave => "cave",
            Self::TaitoF3 => "taito_f3",
            Self::Toaplan2 => "toaplan2",
        }
    }

    const fn catalog_index(self) -> usize {
        match self {
            Self::KonamiTmnt => 0,
            Self::Cave => 1,
            Self::TaitoF3 => 2,
            Self::Toaplan2 => 3,
        }
    }
}

/// Hardware family grouping for research boards.
///
/// A family identity is research metadata only. It cannot be parsed as an
/// [`crate::ArcadeBoardId`] and does not select product media or a runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArcadeResearchBoardFamilyId {
    CapcomCps,
    SnkNeoGeo,
    IgsPgm,
    SegaSystem16,
    KonamiTmnt,
    Cave,
    TaitoF3,
    Toaplan2,
}

impl ArcadeResearchBoardFamilyId {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CapcomCps => "capcom_cps",
            Self::SnkNeoGeo => "snk_neogeo",
            Self::IgsPgm => "igs_pgm",
            Self::SegaSystem16 => "sega_system16",
            Self::KonamiTmnt => "konami_tmnt",
            Self::Cave => "cave",
            Self::TaitoF3 => "taito_f3",
            Self::Toaplan2 => "toaplan2",
        }
    }
}

/// Shape of the immutable identity available at the research media boundary.
///
/// This deliberately describes evidence strength rather than a product media
/// format. In particular, an identity-bound candidate archive is still not an
/// importable cartridge or a compatibility claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArcadeResearchMediaIdentityKind {
    None,
    IdentityBoundCandidateArchive,
    /// A caller-supplied research declaration binds only a selected-set
    /// identity and explicit structural member roles.
    ///
    /// This does not authenticate provenance or bind physical archive length,
    /// archive digest, key identity, or any product-media entitlement.
    CallerSuppliedStructuralSetBinding,
    /// A LanGame-owned or provenance-approved board manifest binds a selected
    /// set, its declared archive members, and every declared dependency.
    ///
    /// This remains research evidence only: the presence of a manifest never
    /// creates a product board, import route, compatibility claim, or launch
    /// authorization.
    BoardManifestBoundSetMedia,
}

/// Exact facts bound into a research media identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeResearchMediaIdentityDescriptor {
    pub kind: ArcadeResearchMediaIdentityKind,
    pub binds_selected_set: bool,
    pub binds_archive_length: bool,
    pub binds_archive_sha256: bool,
    pub binds_selected_key_sha256: bool,
}

/// A named dependency required before a research board can be considered for
/// product admission.
///
/// The names describe LanGame's own future media contract. They are not an
/// import table, compatibility database, or a way to infer a board from a
/// filename, ZIP member list, or CHD header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArcadeResearchMediaDependencyKind {
    /// The board must own an approved manifest before shared media code may
    /// interpret any archive or disk.
    BoardManifest,
    /// Immutable selected-set storage bound by complete archive identity and
    /// declared member digests.
    SelectedSetArchive,
    /// Parent, clone, BIOS, device, or system archive storage listed by the
    /// board manifest. No dependency may be guessed from names.
    DeclaredArchiveDependency,
    /// A declared CHD child plus its complete manifest-ordered parent chain.
    /// Header inspection alone is never enough.
    DeclaredChdChain,
}

impl ArcadeResearchMediaDependencyKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BoardManifest => "board_manifest",
            Self::SelectedSetArchive => "selected_set_archive",
            Self::DeclaredArchiveDependency => "declared_archive_dependency",
            Self::DeclaredChdChain => "declared_chd_chain",
        }
    }
}

/// Whether a dependency is unconditionally necessary or becomes necessary
/// only when a board-owned manifest declares that role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArcadeResearchMediaDependencyRequirement {
    Required,
    RequiredWhenDeclaredByManifest,
}

/// One media dependency in a board's future research contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeResearchMediaDependency {
    pub kind: ArcadeResearchMediaDependencyKind,
    pub requirement: ArcadeResearchMediaDependencyRequirement,
    pub scope: &'static str,
}

/// Independently gated stages of a research board.
///
/// The order is stable because [`ArcadeResearchCatalogEntry::evidence`] uses it
/// for constant-time lookup. Adding a stage requires updating every catalog
/// entry so an omitted product prerequisite cannot default to success.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArcadeResearchDeviceStage {
    MediaIdentity,
    RegionAssembly,
    ExecutableMediaBoundary,
    MainCpuExecutionProbe,
    OpcodeDecryption,
    AudioCpuExecutionProbe,
    Video,
    Audio,
    State,
    /// A fixed, media-bound interaction must reach and remain in a real game
    /// flow with input, audio/video, state, stability, and performance proof.
    /// A CPU PC change, a single frame, or a media inspection cannot satisfy
    /// this gate.
    InteractivePlayability,
    ProductIntegration,
}

impl ArcadeResearchDeviceStage {
    pub const ALL: [Self; 11] = [
        Self::MediaIdentity,
        Self::RegionAssembly,
        Self::ExecutableMediaBoundary,
        Self::MainCpuExecutionProbe,
        Self::OpcodeDecryption,
        Self::AudioCpuExecutionProbe,
        Self::Video,
        Self::Audio,
        Self::State,
        Self::InteractivePlayability,
        Self::ProductIntegration,
    ];
    pub const COUNT: usize = Self::ALL.len();

    const fn catalog_index(self) -> usize {
        match self {
            Self::MediaIdentity => 0,
            Self::RegionAssembly => 1,
            Self::ExecutableMediaBoundary => 2,
            Self::MainCpuExecutionProbe => 3,
            Self::OpcodeDecryption => 4,
            Self::AudioCpuExecutionProbe => 5,
            Self::Video => 6,
            Self::Audio => 7,
            Self::State => 8,
            Self::InteractivePlayability => 9,
            Self::ProductIntegration => 10,
        }
    }
}

/// Evidence state available to a strict research-only catalog.
///
/// There is intentionally no product-ready or compatible variant. Product
/// admission remains owned by the separate [`crate::ArcadeBoardId`] catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArcadeResearchEvidenceStatus {
    /// No accepted implementation or evidence exists for this stage.
    Missing,
    /// A bounded, independently authored research foundation exists, but it
    /// does not establish game compatibility or product readiness.
    ResearchFoundation,
    /// Work must remain closed until the stated prerequisite is satisfied.
    Blocked,
}

/// One stage result in a research board catalog entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeResearchStageEvidence {
    pub stage: ArcadeResearchDeviceStage,
    pub status: ArcadeResearchEvidenceStatus,
    pub scope: &'static str,
}

/// Why a research board has no product entry point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArcadeResearchBoardStatus {
    /// No product media parser, emulator session, import route, authorization
    /// path, or room profile exists for this board.
    Unregistered,
}

/// Immutable product-boundary metadata for a research board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeResearchBoardDescriptor {
    pub id: ArcadeResearchBoardId,
    pub display_name: &'static str,
    pub status: ArcadeResearchBoardStatus,
}

/// Complete research-only catalog entry for one board candidate.
///
/// The existing [`ArcadeResearchBoardDescriptor`] remains the small identity
/// and product-boundary view. This entry adds family, media-identity and device
/// evidence without changing that public structure or registering a product
/// board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcadeResearchCatalogEntry {
    pub board: ArcadeResearchBoardDescriptor,
    pub family: ArcadeResearchBoardFamilyId,
    pub media_identity: ArcadeResearchMediaIdentityDescriptor,
    stages: [ArcadeResearchStageEvidence; ArcadeResearchDeviceStage::COUNT],
}

impl ArcadeResearchCatalogEntry {
    /// Returns the exact evidence record for a stage in constant time.
    pub const fn evidence(&self, stage: ArcadeResearchDeviceStage) -> &ArcadeResearchStageEvidence {
        &self.stages[stage.catalog_index()]
    }

    pub const fn stage_evidence(
        &self,
    ) -> &[ArcadeResearchStageEvidence; ArcadeResearchDeviceStage::COUNT] {
        &self.stages
    }

    /// Returns the board-owned media dependencies required for any future
    /// product admission. This is metadata only; it never opens media or
    /// authorizes import, launch, storage, or a LINK room.
    pub const fn media_dependencies(&self) -> &'static [ArcadeResearchMediaDependency] {
        arcade_research_media_dependencies(self.board.id)
    }

    /// Research entries have no product board ID, so their only valid product
    /// launch state is an explicit denial. Keeping this typed avoids callers
    /// flattening a research label into a launchable Arcade board string.
    pub const fn product_launch_gate(&self) -> ArcadeResearchProductLaunchGate {
        ArcadeResearchProductLaunchGate::DeniedUntilProductBoardRegistration
    }
}

/// Product launch state for an Arcade research entry.
///
/// This is deliberately a denial-only type. A board becomes launchable only
/// by a separate product registration under [`crate::ArcadeBoardId`], after
/// every research gate has been independently satisfied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArcadeResearchProductLaunchGate {
    DeniedUntilProductBoardRegistration,
}

/// The Konami TMNT-family board is an initial explicit research target. It is
/// not a catch-all for Konami hardware with different CPUs, video, audio, or
/// media dependencies.
pub const KONAMI_TMNT_RESEARCH_DESCRIPTOR: ArcadeResearchBoardDescriptor =
    ArcadeResearchBoardDescriptor {
        id: ArcadeResearchBoardId::KonamiTmnt,
        display_name: "Konami TMNT Research",
        status: ArcadeResearchBoardStatus::Unregistered,
    };

/// IGS PGM left this list when it became the product board
/// [`crate::ArcadeBoardId::IgsPgm`] (held by its own admission gate).
pub const ARCADE_RESEARCH_BOARD_DESCRIPTORS: &[ArcadeResearchBoardDescriptor] = &[
    KONAMI_TMNT_RESEARCH_DESCRIPTOR,
    CAVE_RESEARCH_DESCRIPTOR,
    TAITO_F3_RESEARCH_DESCRIPTOR,
    TOAPLAN2_RESEARCH_DESCRIPTOR,
];

/// Caller-supplied structural bindings remain below the product-media
/// boundary. A collection filename, ZIP inventory, CHD header or external
/// compatibility database never creates a media identity or launch route.
const CALLER_SUPPLIED_STRUCTURAL_BINDING_MEDIA_DEPENDENCIES: &[ArcadeResearchMediaDependency] = &[
    ArcadeResearchMediaDependency {
        kind: ArcadeResearchMediaDependencyKind::BoardManifest,
        requirement: ArcadeResearchMediaDependencyRequirement::Required,
        scope: "product admission still requires a LanGame-owned or provenance-approved board manifest that binds one board revision, selected set, exact member roles and every dependency; a caller-supplied structural binding remains research-only",
    },
    ArcadeResearchMediaDependency {
        kind: ArcadeResearchMediaDependencyKind::SelectedSetArchive,
        requirement: ArcadeResearchMediaDependencyRequirement::Required,
        scope: "the selected set storage must be pinned and bound by complete archive identity plus declared member digests before any board-specific region assembly",
    },
    ArcadeResearchMediaDependency {
        kind: ArcadeResearchMediaDependencyKind::DeclaredArchiveDependency,
        requirement: ArcadeResearchMediaDependencyRequirement::RequiredWhenDeclaredByManifest,
        scope: "every parent, clone, BIOS, device or system archive dependency must be explicitly declared by the board manifest and independently verified; none may be inferred from local collection names",
    },
];

const CALLER_SUPPLIED_STRUCTURAL_SET_BINDING_RESEARCH_STAGES: [ArcadeResearchStageEvidence;
    ArcadeResearchDeviceStage::COUNT] = [
    ArcadeResearchStageEvidence {
        stage: ArcadeResearchDeviceStage::MediaIdentity,
        status: ArcadeResearchEvidenceStatus::ResearchFoundation,
        scope: "a shared caller-supplied structural declaration can bind only one selected-set identity and exact member roles; it does not authenticate provenance, bind physical archive length/SHA-256/key identity, establish that a board accepts CHD media, assemble regions or authorize launch",
    },
    ArcadeResearchStageEvidence {
        stage: ArcadeResearchDeviceStage::RegionAssembly,
        status: ArcadeResearchEvidenceStatus::Missing,
        scope: "no independently authored board-specific region map, load transforms or dependency assembly exists",
    },
    ArcadeResearchStageEvidence {
        stage: ArcadeResearchDeviceStage::ExecutableMediaBoundary,
        status: ArcadeResearchEvidenceStatus::Missing,
        scope: "no executable-media contract binds a reviewed board profile to verified physical media",
    },
    ArcadeResearchStageEvidence {
        stage: ArcadeResearchDeviceStage::MainCpuExecutionProbe,
        status: ArcadeResearchEvidenceStatus::Missing,
        scope: "no bounded main CPU, bus, reset or timing probe is implemented for this board identity",
    },
    ArcadeResearchStageEvidence {
        stage: ArcadeResearchDeviceStage::OpcodeDecryption,
        status: ArcadeResearchEvidenceStatus::Missing,
        scope: "no independently sourced code-transformation or executable identity contract is accepted; opaque program media remains non-executable",
    },
    ArcadeResearchStageEvidence {
        stage: ArcadeResearchDeviceStage::AudioCpuExecutionProbe,
        status: ArcadeResearchEvidenceStatus::Missing,
        scope: "no audio execution, command path or timing probe exists for this board identity",
    },
    ArcadeResearchStageEvidence {
        stage: ArcadeResearchDeviceStage::Video,
        status: ArcadeResearchEvidenceStatus::Missing,
        scope: "no board graphics, video timing or verified frame production exists",
    },
    ArcadeResearchStageEvidence {
        stage: ArcadeResearchDeviceStage::Audio,
        status: ArcadeResearchEvidenceStatus::Missing,
        scope: "no sample path, mixing or verified audio output exists",
    },
    ArcadeResearchStageEvidence {
        stage: ArcadeResearchDeviceStage::State,
        status: ArcadeResearchEvidenceStatus::Missing,
        scope: "no save-state schema, replay determinism or recovery evidence exists",
    },
    ArcadeResearchStageEvidence {
        stage: ArcadeResearchDeviceStage::InteractivePlayability,
        status: ArcadeResearchEvidenceStatus::Missing,
        scope: "no media-bound in-game flow proves input, audio/video, state, stability or performance",
    },
    ArcadeResearchStageEvidence {
        stage: ArcadeResearchDeviceStage::ProductIntegration,
        status: ArcadeResearchEvidenceStatus::Blocked,
        scope: "no product board id, media route, kernel adapter, import path or multiplayer integration is registered",
    },
];

const CALLER_SUPPLIED_STRUCTURAL_SET_BINDING_MEDIA_IDENTITY: ArcadeResearchMediaIdentityDescriptor =
    ArcadeResearchMediaIdentityDescriptor {
        kind: ArcadeResearchMediaIdentityKind::CallerSuppliedStructuralSetBinding,
        binds_selected_set: true,
        binds_archive_length: false,
        binds_archive_sha256: false,
        binds_selected_key_sha256: false,
    };

const fn caller_supplied_structural_set_binding_research_catalog_entry(
    board: ArcadeResearchBoardDescriptor,
    family: ArcadeResearchBoardFamilyId,
) -> ArcadeResearchCatalogEntry {
    ArcadeResearchCatalogEntry {
        board,
        family,
        media_identity: CALLER_SUPPLIED_STRUCTURAL_SET_BINDING_MEDIA_IDENTITY,
        stages: CALLER_SUPPLIED_STRUCTURAL_SET_BINDING_RESEARCH_STAGES,
    }
}

/// The Konami TMNT-family research target is not a generic Konami fallback.
/// It has no accepted media, runtime or compatibility evidence yet.
pub const KONAMI_TMNT_RESEARCH_CATALOG_ENTRY: ArcadeResearchCatalogEntry =
    caller_supplied_structural_set_binding_research_catalog_entry(
        KONAMI_TMNT_RESEARCH_DESCRIPTOR,
        ArcadeResearchBoardFamilyId::KonamiTmnt,
    );

/// Exhaustive research-only board catalog.
pub const ARCADE_RESEARCH_CATALOG: &[ArcadeResearchCatalogEntry] = &[
    KONAMI_TMNT_RESEARCH_CATALOG_ENTRY,
    CAVE_RESEARCH_CATALOG_ENTRY,
    TAITO_F3_RESEARCH_CATALOG_ENTRY,
    TOAPLAN2_RESEARCH_CATALOG_ENTRY,
];

pub const fn arcade_research_board_descriptor(
    id: ArcadeResearchBoardId,
) -> &'static ArcadeResearchBoardDescriptor {
    match id {
        ArcadeResearchBoardId::KonamiTmnt => &KONAMI_TMNT_RESEARCH_DESCRIPTOR,
        ArcadeResearchBoardId::Cave => &CAVE_RESEARCH_DESCRIPTOR,
        ArcadeResearchBoardId::TaitoF3 => &TAITO_F3_RESEARCH_DESCRIPTOR,
        ArcadeResearchBoardId::Toaplan2 => &TOAPLAN2_RESEARCH_DESCRIPTOR,
    }
}

/// Looks up a research board without searching or allocating.
pub const fn arcade_research_catalog_entry(
    id: ArcadeResearchBoardId,
) -> &'static ArcadeResearchCatalogEntry {
    &ARCADE_RESEARCH_CATALOG[id.catalog_index()]
}

/// Returns immutable board-contract dependencies for a research candidate.
///
/// The returned data is non-executable and has no path, archive, digest, or
/// game-title lookup. It exists so future implementations must supply a
/// board-owned manifest instead of inferring identity from local collection
/// filenames, CHD headers, or an external compatibility database.
pub const fn arcade_research_media_dependencies(
    id: ArcadeResearchBoardId,
) -> &'static [ArcadeResearchMediaDependency] {
    match id {
        ArcadeResearchBoardId::KonamiTmnt
        | ArcadeResearchBoardId::Cave
        | ArcadeResearchBoardId::TaitoF3
        | ArcadeResearchBoardId::Toaplan2 => CALLER_SUPPLIED_STRUCTURAL_BINDING_MEDIA_DEPENDENCIES,
    }
}

#[cfg(test)]
mod tests;
