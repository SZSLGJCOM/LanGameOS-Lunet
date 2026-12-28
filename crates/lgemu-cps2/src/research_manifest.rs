//! LanGame-owned CPS-2 research board manifests.
//!
//! A [`Cps2ResearchBoardManifest`] describes one compiled-in physical board
//! layout. It binds an already verified candidate snapshot to that layout,
//! then exposes only bounded research execution after opcode preparation: a
//! coupled CPU probe, or a development-only session when the caller also
//! supplies QSound firmware. Neither path grants product, filesystem, room,
//! importer, compatibility, persistence, a serializable and versioned combined
//! board save state, or session save/load/restore capabilities. The underlying
//! probes retain only their explicitly process-local opaque checkpoints.

use crate::{
    Cps2ApprovedSetProfile, Cps2BoardRevision, Cps2ContentIdentity, Cps2EncryptedOpcodeRange,
    Cps2ExecutableMedia, Cps2InputLayout, Cps2MainAudioExecutionProbe, Cps2Media,
    Cps2OpcodePreparation, Cps2OpcodePreparationError, Cps2PhysicalMedia, Cps2PhysicalSetProfile,
    Cps2QSoundProgram, Cps2RegionSizes, armwar_physical_set_profile, armwaru_physical_set_profile,
    avsp_physical_set_profile, avspj_physical_set_profile, avspu_physical_set_profile,
    batcir_physical_set_profile, batcira_physical_set_profile, batcirj_physical_set_profile,
    choko_physical_set_profile, csclub_physical_set_profile, cybots_physical_set_profile,
    ddsom_physical_set_profile, ddtod_physical_set_profile, ddtodj_physical_set_profile,
    ddtodu_physical_set_profile, dimahoo_physical_set_profile, dimahoou_physical_set_profile,
    dstlk_physical_set_profile, dstlka_physical_set_profile, dstlku_physical_set_profile,
    ecofghtr_physical_set_profile, ecofghtru_physical_set_profile, gigawing_physical_set_profile,
    gigawingh_physical_set_profile, hsf2_physical_set_profile, hsf2a_physical_set_profile,
    jyangoku_physical_set_profile, megaman2_physical_set_profile, mmancp2u_physical_set_profile,
    mmatrix_physical_set_profile, mmatrixj_physical_set_profile, mpang_physical_set_profile,
    msh_physical_set_profile, mshvsf_physical_set_profile, mshvsfa_physical_set_profile,
    mshvsfu_physical_set_profile, mvsc_physical_set_profile, mvscu_physical_set_profile,
    nineteen_forty_four_j_physical_set_profile, nineteen_forty_four_physical_set_profile,
    nineteen_forty_four_u_physical_set_profile, nineteen_xx_physical_set_profile,
    nwarr_physical_set_profile, pfghtj_physical_set_profile, progeara_physical_set_profile,
    pzloop2_physical_set_profile, qndream_physical_set_profile, ringdest_physical_set_profile,
    ringdesta_physical_set_profile, ringdesth_physical_set_profile, sfa_physical_set_profile,
    sfa2_physical_set_profile, sfa3_physical_set_profile, sfa3u_physical_set_profile,
    sfz2al_physical_set_profile, sgemf_physical_set_profile, sgemfa_physical_set_profile,
    spf2t_physical_set_profile, ssf2_physical_set_profile, ssf2t_physical_set_profile,
    ssf2ta_physical_set_profile, ssf2tu_physical_set_profile, vhunt2_physical_set_profile,
    vsav_physical_set_profile, vsav2_physical_set_profile, vsava_physical_set_profile,
    vsavu_physical_set_profile, xmcota_physical_set_profile, xmcotau_physical_set_profile,
    xmvsf_physical_set_profile, xmvsfa_physical_set_profile,
};
use std::error::Error;
use std::fmt::{self, Display, Formatter};

pub const CPS2_RESEARCH_BOARD_MANIFEST_CONTRACT_ID: &str =
    "langameos.cps2.research-board-manifest.v1";
pub const CPS2_RESEARCH_EXECUTION_LEASE_CONTRACT_ID: &str =
    "langameos.cps2.research-execution-lease.v1";

/// A crate-owned physical-board description that may bind one immutable
/// candidate snapshot for research.
///
/// The constructor is crate-private so an external caller cannot declare an
/// arbitrary ZIP to be a CPS-2 board. New manifests require a source change
/// and their own review; this still does not constitute product approval.
#[derive(Clone, Debug)]
pub struct Cps2ResearchBoardManifest {
    manifest_id: String,
    manifest_revision: u32,
    physical_layout: Cps2PhysicalSetProfile,
    board_revision: Cps2BoardRevision,
}

impl Cps2ResearchBoardManifest {
    pub(crate) fn new(
        manifest_id: impl Into<String>,
        manifest_revision: u32,
        physical_layout: Cps2PhysicalSetProfile,
        board_revision: Cps2BoardRevision,
    ) -> Result<Self, Cps2ResearchManifestError> {
        let manifest_id = manifest_id.into();

        // Reuse the typed approved-profile validation for the self-owned
        // definition. The all-zero identity is validation-only and never
        // crosses a media boundary; `bind_media` supplies the actual snapshot
        // identity before physical assembly.
        Cps2ApprovedSetProfile::new(
            manifest_id.clone(),
            manifest_revision,
            physical_layout.selected_set_id(),
            [0; 32],
            board_revision.clone(),
            physical_layout.input_capabilities(),
            physical_layout.program_protection(),
            physical_layout.required_regions().clone(),
        )
        .map_err(Cps2ResearchManifestError::InvalidDefinition)?;

        Ok(Self {
            manifest_id,
            manifest_revision,
            physical_layout,
            board_revision,
        })
    }

    pub fn manifest_id(&self) -> &str {
        &self.manifest_id
    }

    pub const fn manifest_revision(&self) -> u32 {
        self.manifest_revision
    }

    pub fn selected_set_id(&self) -> &str {
        self.physical_layout.selected_set_id()
    }

    pub fn board_revision(&self) -> &Cps2BoardRevision {
        &self.board_revision
    }

    pub const fn input_layout(&self) -> Cps2InputLayout {
        self.physical_layout.input_layout()
    }

    /// Materializes the declared physical regions from the already verified
    /// archive snapshot and binds their exact identity to this manifest.
    ///
    /// This never reopens a path, guesses a layout from member names, or
    /// accepts a set/key selection that differs from this manifest.
    pub fn bind_media(
        &self,
        media: &Cps2Media,
    ) -> Result<Cps2ResearchBoundMedia, Cps2ResearchManifestError> {
        let region_manifest = self
            .physical_layout
            .materialize_region_manifest(media)
            .map_err(Cps2ResearchManifestError::MediaBinding)?;
        let approved_profile = Cps2ApprovedSetProfile::new(
            self.manifest_id.clone(),
            self.manifest_revision,
            self.physical_layout.selected_set_id(),
            media.identity().identity_sha256(),
            self.board_revision.clone(),
            self.physical_layout.input_capabilities(),
            self.physical_layout.program_protection(),
            self.physical_layout.required_regions().clone(),
        )
        .map_err(Cps2ResearchManifestError::InvalidDefinition)?;
        let physical = Cps2PhysicalMedia::assemble(media, &region_manifest, &approved_profile)
            .map_err(Cps2ResearchManifestError::MediaBinding)?;

        Ok(Cps2ResearchBoundMedia {
            manifest_id: self.manifest_id.clone(),
            manifest_revision: self.manifest_revision,
            input_layout: self.physical_layout.input_layout(),
            content_identity: media.identity().clone(),
            media: media.clone(),
            physical,
        })
    }
}

/// Compiled-in research manifest for the Quiz Nanairo Dreams layout.
///
/// It remains unavailable to product board dispatch even when a caller binds
/// a matching local snapshot successfully.
pub fn qndream_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "qndream.cps2.research",
        1,
        qndream_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original Marvel Vs. Capcom layout.
///
/// The manifest is an explicit, per-set declaration rather than a generic
/// archive classifier. It remains unavailable to product board dispatch even
/// when a caller binds a matching local snapshot successfully.
pub fn mvsc_research_board_manifest() -> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError>
{
    Cps2ResearchBoardManifest::new(
        "mvsc.cps2.research",
        1,
        mvsc_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original Super Street Fighter II layout.
///
/// The revision is the shared, source-bound CPS-2 research wiring label used
/// by this bounded host. It does not identify or certify a physical board
/// revision for every SSF2 cabinet or archive variant.
pub fn ssf2_research_board_manifest() -> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError>
{
    Cps2ResearchBoardManifest::new(
        "ssf2.cps2.research",
        1,
        ssf2_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original 1944: The Loop Master layout.
///
/// This declares one selected encrypted CPS-2 snapshot and its 2-button
/// cabinet wiring. It is not a generic parent/clone resolver and remains
/// unavailable to product board dispatch after a successful local binding.
pub fn nineteen_forty_four_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "1944.cps2.research",
        1,
        nineteen_forty_four_physical_set_profile()
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original 19XX layout.
///
/// The physical graphics aperture is sparse, so this manifest binds one exact
/// media arrangement instead of treating its common CPS-2 key shape as a
/// generic archive compatibility signal.
pub fn nineteen_xx_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "19xx.cps2.research",
        1,
        nineteen_xx_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original Super Puzzle Fighter II Turbo layout.
///
/// The selected media includes a zero-filled graphics prefix and discontiguous
/// audio ROM ranges. It remains a single encrypted media binding, not a
/// generic CPS-2 archive compatibility route.
pub fn spf2t_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "spf2t.cps2.research",
        1,
        spf2t_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original Dungeons & Dragons: Tower of Doom layout.
///
/// This binds the selected six-button CPS-2 cabinet and exact mixed graphics
/// ROM banks to one encrypted research board; it does not broaden product
/// board dispatch or resolve alternate archive revisions.
pub fn ddtod_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "ddtod.cps2.research",
        1,
        ddtod_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original Street Fighter Alpha / Zero layout.
pub fn sfa_research_board_manifest() -> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError>
{
    Cps2ResearchBoardManifest::new(
        "sfa.cps2.research",
        1,
        sfa_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original Hyper Street Fighter II layout.
pub fn hsf2_research_board_manifest() -> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError>
{
    Cps2ResearchBoardManifest::new(
        "hsf2.cps2.research",
        1,
        hsf2_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original Marvel Super Heroes layout.
pub fn msh_research_board_manifest() -> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError>
{
    Cps2ResearchBoardManifest::new(
        "msh.cps2.research",
        1,
        msh_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original X-Men: Children of the Atom layout.
pub fn xmcota_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "xmcota.cps2.research",
        1,
        xmcota_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original Vampire Savior layout.
pub fn vsav_research_board_manifest() -> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError>
{
    Cps2ResearchBoardManifest::new(
        "vsav.cps2.research",
        1,
        vsav_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original Armored Warriors layout.
pub fn armwar_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "armwar.cps2.research",
        1,
        armwar_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original Giga Wing layout.
pub fn gigawing_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "gigawing.cps2.research",
        1,
        gigawing_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Compiled-in research manifest for the original Dimahoo layout.
pub fn dimahoo_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "dimahoo.cps2.research",
        1,
        dimahoo_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn sfa2_research_board_manifest() -> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError>
{
    Cps2ResearchBoardManifest::new(
        "sfa2.cps2.research",
        1,
        sfa2_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn sfa3_research_board_manifest() -> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError>
{
    Cps2ResearchBoardManifest::new(
        "sfa3.cps2.research",
        1,
        sfa3_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn mshvsf_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "mshvsf.cps2.research",
        1,
        mshvsf_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn xmvsf_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "xmvsf.cps2.research",
        1,
        xmvsf_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn ddsom_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "ddsom.cps2.research",
        1,
        ddsom_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn cybots_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "cybots.cps2.research",
        1,
        cybots_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn dstlk_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "dstlk.cps2.research",
        1,
        dstlk_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn nwarr_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "nwarr.cps2.research",
        1,
        nwarr_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn vsav2_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "vsav2.cps2.research",
        1,
        vsav2_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn vhunt2_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "vhunt2.cps2.research",
        1,
        vhunt2_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn ssf2t_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "ssf2t.cps2.research",
        1,
        ssf2t_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn avsp_research_board_manifest() -> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError>
{
    Cps2ResearchBoardManifest::new(
        "avsp.cps2.research",
        1,
        avsp_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn batcir_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "batcir.cps2.research",
        1,
        batcir_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn choko_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "choko.cps2.research",
        1,
        choko_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn csclub_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "csclub.cps2.research",
        1,
        csclub_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn ecofghtr_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "ecofghtr.cps2.research",
        1,
        ecofghtr_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn jyangoku_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "jyangoku.cps2.research",
        1,
        jyangoku_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn mmancp2u_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "mmancp2u.cps2.research",
        1,
        mmancp2u_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn megaman2_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "megaman2.cps2.research",
        1,
        megaman2_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn mmatrix_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "mmatrix.cps2.research",
        1,
        mmatrix_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn mpang_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "mpang.cps2.research",
        1,
        mpang_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn progeara_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "progeara.cps2.research",
        1,
        progeara_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn pzloop2_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "pzloop2.cps2.research",
        1,
        pzloop2_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn ringdest_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "ringdest.cps2.research",
        1,
        ringdest_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn sfz2al_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "sfz2al.cps2.research",
        1,
        sfz2al_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

pub fn pfghtj_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "pfghtj.cps2.research",
        1,
        pfghtj_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn sgemfa_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "sgemfa.cps2.research",
        1,
        sgemfa_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn avspu_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "avspu.cps2.research",
        1,
        avspu_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn ddtodj_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "ddtodj.cps2.research",
        1,
        ddtodj_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn mvscu_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "mvscu.cps2.research",
        1,
        mvscu_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn sfa3u_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "sfa3u.cps2.research",
        1,
        sfa3u_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn hsf2a_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "hsf2a.cps2.research",
        1,
        hsf2a_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn mmatrixj_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "mmatrixj.cps2.research",
        1,
        mmatrixj_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn nineteen_forty_four_j_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "1944j.cps2.research",
        1,
        nineteen_forty_four_j_physical_set_profile()
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn dimahoou_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "dimahoou.cps2.research",
        1,
        dimahoou_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn mshvsfu_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "mshvsfu.cps2.research",
        1,
        mshvsfu_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn ecofghtru_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "ecofghtru.cps2.research",
        1,
        ecofghtru_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn ddtodu_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "ddtodu.cps2.research",
        1,
        ddtodu_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn ssf2tu_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "ssf2tu.cps2.research",
        1,
        ssf2tu_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn avspj_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "avspj.cps2.research",
        1,
        avspj_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn dstlku_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "dstlku.cps2.research",
        1,
        dstlku_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn ringdesta_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "ringdesta.cps2.research",
        1,
        ringdesta_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn armwaru_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "armwaru.cps2.research",
        1,
        armwaru_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn xmvsfa_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "xmvsfa.cps2.research",
        1,
        xmvsfa_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn batcira_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "batcira.cps2.research",
        1,
        batcira_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn vsavu_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "vsavu.cps2.research",
        1,
        vsavu_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn vsava_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "vsava.cps2.research",
        1,
        vsava_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn gigawingh_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "gigawingh.cps2.research",
        1,
        gigawingh_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn nineteen_forty_four_u_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "1944u.cps2.research",
        1,
        nineteen_forty_four_u_physical_set_profile()
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn xmcotau_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "xmcotau.cps2.research",
        1,
        xmcotau_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn dstlka_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "dstlka.cps2.research",
        1,
        dstlka_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn ssf2ta_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "ssf2ta.cps2.research",
        1,
        ssf2ta_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn ringdesth_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "ringdesth.cps2.research",
        1,
        ringdesth_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn mshvsfa_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "mshvsfa.cps2.research",
        1,
        mshvsfa_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn batcirj_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "batcirj.cps2.research",
        1,
        batcirj_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}
pub fn sgemf_research_board_manifest()
-> Result<Cps2ResearchBoardManifest, Cps2ResearchManifestError> {
    Cps2ResearchBoardManifest::new(
        "sgemf.cps2.research",
        1,
        sgemf_physical_set_profile().map_err(Cps2ResearchManifestError::InvalidDefinition)?,
        Cps2BoardRevision::new("cps2-b-93646b-6")
            .map_err(Cps2ResearchManifestError::InvalidDefinition)?,
    )
}

/// Exact physical media bound to one self-owned research board manifest.
///
/// Its physical media and ZIP key remain private. Consuming this type is the
/// only way this module reaches opcode preparation.
pub struct Cps2ResearchBoundMedia {
    manifest_id: String,
    manifest_revision: u32,
    input_layout: Cps2InputLayout,
    content_identity: Cps2ContentIdentity,
    media: Cps2Media,
    physical: Cps2PhysicalMedia,
}

impl Cps2ResearchBoundMedia {
    pub fn manifest_id(&self) -> &str {
        &self.manifest_id
    }

    pub const fn manifest_revision(&self) -> u32 {
        self.manifest_revision
    }

    pub fn selected_set_id(&self) -> &str {
        self.content_identity.selected_set_id()
    }

    pub const fn content_identity_sha256(&self) -> [u8; 32] {
        self.content_identity.identity_sha256()
    }

    /// Returns only the declared region capacities of the bound physical
    /// media. It does not expose ROM bytes or a board execution view.
    pub fn region_sizes(&self) -> Cps2RegionSizes {
        self.physical.region_sizes()
    }

    /// Prepares opcodes using exactly the selected key in the already bound
    /// archive. The caller cannot supply a different key or obtain raw board
    /// media through this research-only path.
    pub fn prepare(self) -> Result<Cps2ResearchExecutionLease, Cps2ResearchManifestError> {
        let executable = Cps2ExecutableMedia::prepare(
            self.physical,
            Cps2OpcodePreparation::from_key_bytes(*self.media.selected_key()),
        )
        .map_err(Cps2ResearchManifestError::OpcodePreparation)?;

        Ok(Cps2ResearchExecutionLease {
            manifest_id: self.manifest_id,
            manifest_revision: self.manifest_revision,
            input_layout: self.input_layout,
            executable,
        })
    }
}

impl fmt::Debug for Cps2ResearchBoundMedia {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps2ResearchBoundMedia")
            .field("contract_id", &CPS2_RESEARCH_BOARD_MANIFEST_CONTRACT_ID)
            .field("manifest_id", &self.manifest_id)
            .field("manifest_revision", &self.manifest_revision)
            .field("selected_set_id", &self.selected_set_id())
            .field("content_identity_sha256", &self.content_identity_sha256())
            .finish_non_exhaustive()
    }
}

/// Prepared media that can open the bounded coupled CPU research probe or be
/// consumed by the development-only research session driver. It has no raw
/// board-media accessor, product launch capability, persistence, serializable
/// and versioned combined-board state, session save/load/restore API, or room
/// identity. The underlying probes retain their process-local opaque
/// checkpoints.
pub struct Cps2ResearchExecutionLease {
    manifest_id: String,
    manifest_revision: u32,
    input_layout: Cps2InputLayout,
    executable: Cps2ExecutableMedia,
}

impl Cps2ResearchExecutionLease {
    pub fn manifest_id(&self) -> &str {
        &self.manifest_id
    }

    pub const fn manifest_revision(&self) -> u32 {
        self.manifest_revision
    }

    pub fn selected_set_id(&self) -> &str {
        self.executable.profile().selected_set_id()
    }

    pub const fn content_identity_sha256(&self) -> [u8; 32] {
        self.executable.content_identity_sha256()
    }

    pub const fn execution_identity_sha256(&self) -> [u8; 32] {
        self.executable.execution_identity_sha256()
    }

    pub fn cipher_implementation_revision(&self) -> &str {
        self.executable.cipher_implementation_revision()
    }

    /// Returns the key-record-derived opcode-address interval without exposing
    /// key material, ROM bytes, or a raw board-media view.
    ///
    /// This mirrors the prepared executable's existing metadata so callers can
    /// diagnose whether a reset-vector address is expected to use the
    /// transformed opcode view.
    pub const fn encrypted_opcode_range(&self) -> Cps2EncryptedOpcodeRange {
        self.executable.encrypted_opcode_range()
    }

    /// Opens the existing bounded coupled CPU probe with the manifest's
    /// cabinet wiring. Probe construction can still fail for incomplete CPU
    /// support; success is not a game boot or product readiness signal.
    pub fn open_main_audio_probe(
        &self,
    ) -> Result<Cps2MainAudioExecutionProbe, Cps2ResearchManifestError> {
        Cps2MainAudioExecutionProbe::new_with_input_layout(
            self.executable.as_board_media(),
            self.input_layout,
        )
        .map_err(Cps2ResearchManifestError::ProbeConstruction)
    }

    /// Opens the coupled probe with a QSound table source (caller-supplied
    /// firmware or the builtin tables). The HLE binds only to the sample-ROM
    /// region already admitted by this lease; no firmware discovery,
    /// persistence, or product route is performed.
    pub fn open_main_audio_probe_with_qsound_firmware(
        &self,
        firmware: impl Into<Cps2QSoundProgram>,
    ) -> Result<Cps2MainAudioExecutionProbe, Cps2ResearchManifestError> {
        Cps2MainAudioExecutionProbe::new_with_input_layout_and_qsound_firmware(
            self.executable.as_board_media(),
            self.input_layout,
            firmware,
        )
        .map_err(Cps2ResearchManifestError::ProbeConstruction)
    }

    #[cfg(test)]
    pub(crate) fn from_plaintext_fixture(
        manifest_id: impl Into<String>,
        manifest_revision: u32,
        input_layout: Cps2InputLayout,
        physical: Cps2PhysicalMedia,
    ) -> Result<Self, Cps2ResearchManifestError> {
        let executable = Cps2ExecutableMedia::prepare_plaintext_fixture(physical)
            .map_err(Cps2ResearchManifestError::OpcodePreparation)?;
        Ok(Self {
            manifest_id: manifest_id.into(),
            manifest_revision,
            input_layout,
            executable,
        })
    }
}

impl fmt::Debug for Cps2ResearchExecutionLease {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps2ResearchExecutionLease")
            .field("contract_id", &CPS2_RESEARCH_EXECUTION_LEASE_CONTRACT_ID)
            .field("manifest_id", &self.manifest_id)
            .field("manifest_revision", &self.manifest_revision)
            .field("selected_set_id", &self.selected_set_id())
            .field("content_identity_sha256", &self.content_identity_sha256())
            .field(
                "execution_identity_sha256",
                &self.execution_identity_sha256(),
            )
            .field(
                "cipher_implementation_revision",
                &self.cipher_implementation_revision(),
            )
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum Cps2ResearchManifestError {
    InvalidDefinition(String),
    MediaBinding(String),
    OpcodePreparation(Cps2OpcodePreparationError),
    ProbeConstruction(String),
}

impl Display for Cps2ResearchManifestError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDefinition(reason) => {
                write!(formatter, "invalid CPS-2 research board manifest: {reason}")
            }
            Self::MediaBinding(reason) => {
                write!(formatter, "CPS-2 research media binding failed: {reason}")
            }
            Self::OpcodePreparation(error) => {
                write!(
                    formatter,
                    "CPS-2 research opcode preparation failed: {error}"
                )
            }
            Self::ProbeConstruction(reason) => {
                write!(
                    formatter,
                    "CPS-2 research probe construction failed: {reason}"
                )
            }
        }
    }
}

impl Error for Cps2ResearchManifestError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::OpcodePreparation(error) => Some(error),
            Self::InvalidDefinition(_) | Self::MediaBinding(_) | Self::ProbeConstruction(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CPS2_RESEARCH_PLATFORM_ID, Cps2ContentManifest, Cps2InputCapabilities, Cps2LoadTransform,
        Cps2PhysicalRomLoad, Cps2PhysicalRomMember, Cps2ProgramProtection, Cps2Region,
        Cps2RegionSizes, Cps2RequiredRegions, cps2_product_status, product_board_descriptor,
    };
    use lgemu_arcade_contract::ArcadeBoardId;
    use sha2::{Digest, Sha256};
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions as FileOptions;

    #[test]
    fn compiled_manifest_binds_a_single_verified_snapshot_to_its_declared_layout() {
        let (board_manifest, media) = fixture();

        let bound = board_manifest.bind_media(&media).unwrap();

        assert_eq!(bound.manifest_id(), "fixture.cps2.research");
        assert_eq!(bound.manifest_revision(), 1);
        assert_eq!(bound.selected_set_id(), "fixture");
        assert_eq!(
            bound.content_identity_sha256(),
            media.identity().identity_sha256()
        );
        let debug = format!("{bound:?}");
        assert!(!debug.contains("selected_key"));
        assert!(!debug.contains("165, 165"));
    }

    #[test]
    fn compiled_manifest_rejects_a_candidate_with_a_different_key_member_path() {
        let (board_manifest, _) = fixture();
        let archive = archive(&[
            ("keys/fixture.key", &[0xa5; 20]),
            ("program.03", &[0x10, 0x11, 0x12, 0x13]),
            ("graphics.13m", &[0x20, 0x21, 0x22, 0x23]),
            ("audio.01", &[0x30, 0x31, 0x32, 0x33]),
            ("samples.11m", &[0x40, 0x41, 0x42, 0x43]),
        ]);
        let media = candidate_media("fixture", &archive);

        let error = board_manifest.bind_media(&media).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("physical profile expects key fixture.key")
        );
    }

    #[test]
    fn prepared_lease_remains_research_only_and_exposes_no_product_board() {
        let (board_manifest, media) = fixture();

        let lease = board_manifest
            .bind_media(&media)
            .unwrap()
            .prepare()
            .unwrap();

        assert_eq!(lease.manifest_id(), "fixture.cps2.research");
        assert_eq!(lease.selected_set_id(), "fixture");
        assert_eq!(
            lease.content_identity_sha256(),
            media.identity().identity_sha256()
        );
        assert_ne!(lease.execution_identity_sha256(), [0; 32]);
        assert!(cps2_product_status().is_product_launchable());
        // Room launch admits the same exact board media; neither certifies the research manifest.
        assert!(cps2_product_status().is_link_launchable());
        assert_eq!(
            product_board_descriptor().admission,
            lgemu_arcade_contract::ArcadeBoardAdmission::RuntimeRegistered
        );
        assert_eq!(
            ArcadeBoardId::parse(CPS2_RESEARCH_PLATFORM_ID),
            Ok(ArcadeBoardId::CapcomCps2)
        );
    }

    #[test]
    fn qndream_manifest_is_compiled_as_research_only_layout() {
        let manifest = qndream_research_board_manifest().unwrap();

        assert_eq!(manifest.manifest_id(), "qndream.cps2.research");
        assert_eq!(manifest.manifest_revision(), 1);
        assert_eq!(manifest.selected_set_id(), "qndream");
        assert_eq!(manifest.input_layout(), Cps2InputLayout::QuizFourButtons);
        assert_eq!(manifest.board_revision().as_str(), "cps2-b-93646b-6");
    }

    #[test]
    fn mvsc_manifest_is_compiled_as_research_only_layout() {
        let manifest = mvsc_research_board_manifest().unwrap();

        assert_eq!(manifest.manifest_id(), "mvsc.cps2.research");
        assert_eq!(manifest.manifest_revision(), 1);
        assert_eq!(manifest.selected_set_id(), "mvsc");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
        assert_eq!(manifest.board_revision().as_str(), "cps2-b-93646b-6");
    }

    #[test]
    fn ssf2_manifest_is_compiled_as_research_only_layout() {
        let manifest = ssf2_research_board_manifest().unwrap();

        assert_eq!(manifest.manifest_id(), "ssf2.cps2.research");
        assert_eq!(manifest.manifest_revision(), 1);
        assert_eq!(manifest.selected_set_id(), "ssf2");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
        assert_eq!(manifest.board_revision().as_str(), "cps2-b-93646b-6");
    }

    #[test]
    fn nineteen_forty_four_manifest_is_compiled_as_research_only_layout() {
        let manifest = nineteen_forty_four_research_board_manifest().unwrap();

        assert_eq!(manifest.manifest_id(), "1944.cps2.research");
        assert_eq!(manifest.manifest_revision(), 1);
        assert_eq!(manifest.selected_set_id(), "1944");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerTwoButtons
        );
        assert_eq!(manifest.board_revision().as_str(), "cps2-b-93646b-6");
    }

    #[test]
    fn nineteen_xx_manifest_is_compiled_as_research_only_layout() {
        let manifest = nineteen_xx_research_board_manifest().unwrap();

        assert_eq!(manifest.manifest_id(), "19xx.cps2.research");
        assert_eq!(manifest.manifest_revision(), 1);
        assert_eq!(manifest.selected_set_id(), "19xx");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerTwoButtons
        );
        assert_eq!(manifest.board_revision().as_str(), "cps2-b-93646b-6");
    }

    #[test]
    fn spf2t_manifest_is_compiled_as_research_only_layout() {
        let manifest = spf2t_research_board_manifest().unwrap();

        assert_eq!(manifest.manifest_id(), "spf2t.cps2.research");
        assert_eq!(manifest.manifest_revision(), 1);
        assert_eq!(manifest.selected_set_id(), "spf2t");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerTwoButtons
        );
        assert_eq!(manifest.board_revision().as_str(), "cps2-b-93646b-6");
    }

    #[test]
    fn ddtod_manifest_is_compiled_as_research_only_layout() {
        let manifest = ddtod_research_board_manifest().unwrap();

        assert_eq!(manifest.manifest_id(), "ddtod.cps2.research");
        assert_eq!(manifest.manifest_revision(), 1);
        assert_eq!(manifest.selected_set_id(), "ddtod");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::FourPlayerFourButtons
        );
        assert_eq!(manifest.board_revision().as_str(), "cps2-b-93646b-6");
    }

    #[test]
    fn sfa_manifest_is_compiled_as_research_only_layout() {
        let manifest = sfa_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "sfa.cps2.research");
        assert_eq!(manifest.selected_set_id(), "sfa");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn hsf2_manifest_is_compiled_as_research_only_layout() {
        let manifest = hsf2_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "hsf2.cps2.research");
        assert_eq!(manifest.selected_set_id(), "hsf2");
    }

    #[test]
    fn msh_manifest_is_compiled_as_research_only_layout() {
        let manifest = msh_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "msh.cps2.research");
        assert_eq!(manifest.selected_set_id(), "msh");
    }

    #[test]
    fn xmcota_manifest_is_compiled_as_research_only_layout() {
        let manifest = xmcota_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "xmcota.cps2.research");
        assert_eq!(manifest.selected_set_id(), "xmcota");
    }

    #[test]
    fn vsav_manifest_is_compiled_as_research_only_layout() {
        let manifest = vsav_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "vsav.cps2.research");
        assert_eq!(manifest.selected_set_id(), "vsav");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn armwar_manifest_is_compiled_as_research_only_layout() {
        let manifest = armwar_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "armwar.cps2.research");
        assert_eq!(manifest.selected_set_id(), "armwar");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::ThreePlayerThreeButtons
        );
    }

    #[test]
    fn gigawing_manifest_is_compiled_as_research_only_layout() {
        let manifest = gigawing_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "gigawing.cps2.research");
        assert_eq!(manifest.selected_set_id(), "gigawing");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerTwoButtons
        );
    }

    #[test]
    fn dimahoo_manifest_is_compiled_as_research_only_layout() {
        let manifest = dimahoo_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "dimahoo.cps2.research");
        assert_eq!(manifest.selected_set_id(), "dimahoo");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtons
        );
    }

    #[test]
    fn sfa2_manifest_is_compiled_as_research_only_layout() {
        let manifest = sfa2_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "sfa2.cps2.research");
        assert_eq!(manifest.selected_set_id(), "sfa2");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn sfa3_manifest_is_compiled_as_research_only_layout() {
        let manifest = sfa3_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "sfa3.cps2.research");
        assert_eq!(manifest.selected_set_id(), "sfa3");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn mshvsf_manifest_is_compiled_as_research_only_layout() {
        let manifest = mshvsf_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "mshvsf.cps2.research");
        assert_eq!(manifest.selected_set_id(), "mshvsf");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn xmvsf_manifest_is_compiled_as_research_only_layout() {
        let manifest = xmvsf_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "xmvsf.cps2.research");
        assert_eq!(manifest.selected_set_id(), "xmvsf");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn ddsom_manifest_is_compiled_as_research_only_layout() {
        let manifest = ddsom_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "ddsom.cps2.research");
        assert_eq!(manifest.selected_set_id(), "ddsom");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::FourPlayerFourButtons
        );
    }

    #[test]
    fn cybots_manifest_is_compiled_as_research_only_layout() {
        let manifest = cybots_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "cybots.cps2.research");
        assert_eq!(manifest.selected_set_id(), "cybots");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn dstlk_manifest_is_compiled_as_research_only_layout() {
        let manifest = dstlk_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "dstlk.cps2.research");
        assert_eq!(manifest.selected_set_id(), "dstlk");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn nwarr_manifest_is_compiled_as_research_only_layout() {
        let manifest = nwarr_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "nwarr.cps2.research");
        assert_eq!(manifest.selected_set_id(), "nwarr");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn vsav2_manifest_is_compiled_as_research_only_layout() {
        let manifest = vsav2_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "vsav2.cps2.research");
        assert_eq!(manifest.selected_set_id(), "vsav2");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn vhunt2_manifest_is_compiled_as_research_only_layout() {
        let manifest = vhunt2_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "vhunt2.cps2.research");
        assert_eq!(manifest.selected_set_id(), "vhunt2");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn ssf2t_manifest_is_compiled_as_research_only_layout() {
        let manifest = ssf2t_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "ssf2t.cps2.research");
        assert_eq!(manifest.selected_set_id(), "ssf2t");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn avsp_manifest_is_compiled_as_research_only_layout() {
        let manifest = avsp_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "avsp.cps2.research");
        assert_eq!(manifest.selected_set_id(), "avsp");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::ThreePlayerThreeButtons
        );
    }

    #[test]
    fn batcir_manifest_is_compiled_as_research_only_layout() {
        let manifest = batcir_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "batcir.cps2.research");
        assert_eq!(manifest.selected_set_id(), "batcir");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::FourPlayerTwoButtons
        );
    }

    #[test]
    fn choko_manifest_is_compiled_as_research_only_layout() {
        let manifest = choko_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "choko.cps2.research");
        assert_eq!(manifest.selected_set_id(), "choko");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::OnePlayerThreeButtons
        );
    }

    #[test]
    fn csclub_manifest_is_compiled_as_research_only_layout() {
        let manifest = csclub_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "csclub.cps2.research");
        assert_eq!(manifest.selected_set_id(), "csclub");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtons
        );
    }

    #[test]
    fn ecofghtr_manifest_is_compiled_as_research_only_layout() {
        let manifest = ecofghtr_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "ecofghtr.cps2.research");
        assert_eq!(manifest.selected_set_id(), "ecofghtr");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtonsWithSpinners
        );
    }

    #[test]
    fn jyangoku_manifest_is_compiled_as_research_only_layout() {
        let manifest = jyangoku_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "jyangoku.cps2.research");
        assert_eq!(manifest.selected_set_id(), "jyangoku");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::OnePlayerTwoButtons
        );
    }

    #[test]
    fn mmancp2u_manifest_is_compiled_as_research_only_layout() {
        let manifest = mmancp2u_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "mmancp2u.cps2.research");
        assert_eq!(manifest.selected_set_id(), "mmancp2u");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtons
        );
    }

    #[test]
    fn megaman2_manifest_is_compiled_as_research_only_layout() {
        let manifest = megaman2_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "megaman2.cps2.research");
        assert_eq!(manifest.selected_set_id(), "megaman2");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtons
        );
    }

    #[test]
    fn mmatrix_manifest_is_compiled_as_research_only_layout() {
        let manifest = mmatrix_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "mmatrix.cps2.research");
        assert_eq!(manifest.selected_set_id(), "mmatrix");
        assert_eq!(manifest.input_layout(), Cps2InputLayout::TwoPlayerOneButton);
    }

    #[test]
    fn mpang_manifest_is_compiled_as_research_only_layout() {
        let manifest = mpang_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "mpang.cps2.research");
        assert_eq!(manifest.selected_set_id(), "mpang");
        assert_eq!(manifest.input_layout(), Cps2InputLayout::TwoPlayerOneButton);
    }

    #[test]
    fn progeara_manifest_is_compiled_as_research_only_layout() {
        let manifest = progeara_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "progeara.cps2.research");
        assert_eq!(manifest.selected_set_id(), "progeara");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtons
        );
    }

    #[test]
    fn pzloop2_manifest_is_compiled_as_research_only_layout() {
        let manifest = pzloop2_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "pzloop2.cps2.research");
        assert_eq!(manifest.selected_set_id(), "pzloop2");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerOneButtonWithPaddles
        );
    }

    #[test]
    fn ringdest_manifest_is_compiled_as_research_only_layout() {
        let manifest = ringdest_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "ringdest.cps2.research");
        assert_eq!(manifest.selected_set_id(), "ringdest");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn sfz2al_manifest_is_compiled_as_research_only_layout() {
        let manifest = sfz2al_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "sfz2al.cps2.research");
        assert_eq!(manifest.selected_set_id(), "sfz2al");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
    }

    #[test]
    fn sgemf_manifest_is_compiled_as_research_only_layout() {
        let manifest = sgemf_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "sgemf.cps2.research");
        assert_eq!(manifest.selected_set_id(), "sgemf");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtons
        );
    }

    #[test]
    fn pfghtj_manifest_is_compiled_as_research_only_layout() {
        let manifest = pfghtj_research_board_manifest().unwrap();
        assert_eq!(manifest.manifest_id(), "pfghtj.cps2.research");
        assert_eq!(manifest.selected_set_id(), "pfghtj");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerThreeButtons
        );
    }
    fn fixture() -> (Cps2ResearchBoardManifest, Cps2Media) {
        let board_manifest = Cps2ResearchBoardManifest::new(
            "fixture.cps2.research",
            1,
            Cps2PhysicalSetProfile::new(
                "fixture.cps2",
                "fixture",
                "fixture.key",
                Cps2ProgramProtection::EncryptedOpcodes,
                Cps2InputLayout::TwoPlayerSixButtons,
                Cps2RequiredRegions::complete(Cps2RegionSizes {
                    main_cpu: 4,
                    graphics: 4,
                    audio_cpu: 4,
                    qsound_samples: 4,
                }),
                vec![
                    member("program.03", Cps2Region::MainCpu),
                    member("graphics.13m", Cps2Region::Graphics),
                    member("audio.01", Cps2Region::AudioCpu),
                    member("samples.11m", Cps2Region::QSoundSamples),
                ],
            )
            .unwrap(),
            Cps2BoardRevision::new("fixture-cps2-board").unwrap(),
        )
        .unwrap();
        let archive = archive(&[
            ("fixture.key", &[0xa5; 20]),
            ("program.03", &[0x10, 0x11, 0x12, 0x13]),
            ("graphics.13m", &[0x20, 0x21, 0x22, 0x23]),
            ("audio.01", &[0x30, 0x31, 0x32, 0x33]),
            ("samples.11m", &[0x40, 0x41, 0x42, 0x43]),
        ]);

        (board_manifest, candidate_media("fixture", &archive))
    }

    fn member(path: &str, region: Cps2Region) -> Cps2PhysicalRomMember {
        Cps2PhysicalRomMember::new(
            path,
            4,
            vec![Cps2PhysicalRomLoad::new(
                0,
                4,
                region,
                0,
                Cps2LoadTransform::Direct,
            )],
        )
    }

    fn candidate_media(selected_set_id: &str, archive: &[u8]) -> Cps2Media {
        let manifest = Cps2ContentManifest::new(
            selected_set_id,
            archive.len() as u64,
            Sha256::digest(archive).into(),
        )
        .unwrap();
        Cps2Media::parse_candidate_from_reader(Cursor::new(archive), &manifest).unwrap()
    }

    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = FileOptions::default().last_modified_time(zip::DateTime::default());
        for (name, bytes) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn manifest_uses_the_layout_input_capabilities() {
        let (manifest, _) = fixture();

        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
        assert_eq!(
            Cps2InputCapabilities::for_layout(manifest.input_layout()).players(),
            2
        );
    }
}
