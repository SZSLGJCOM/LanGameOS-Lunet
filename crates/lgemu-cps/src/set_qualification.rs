//! Exact-set CPS-1 development-assessment registry.
//!
//! This registry records how far each development case has progressed against
//! LanGame's engineering evidence standard. It is intentionally separate from
//! the player launch path. A complete, strict CPS-1 archive is admitted or
//! rejected by the media parser and current runtime profile, never by whether
//! an external-oracle comparison has been completed for that title.

use std::fmt;

#[cfg(test)]
use emulator_qualification::validate_rom_development_evidence;
pub use emulator_qualification::{
    RomDevelopmentEvidence as Cps1DevelopmentEvidence,
    RomDevelopmentStatus as Cps1DevelopmentStatus, RomEvidenceDimension as Cps1EvidenceDimension,
};

use crate::romdb::{
    CAPTCOMM_LAYOUT, CAPTCOMMJ_LAYOUT, CAPTCOMMJR1_LAYOUT, CAPTCOMMR1_LAYOUT, CAPTCOMMU_LAYOUT,
    CPS1_1941_LAYOUT, CPS1_1941R1_LAYOUT, CPS1_1941U_LAYOUT, CpsLayout, DINO_LAYOUT, DINOA_LAYOUT,
    DINOJ_LAYOUT, DINOU_LAYOUT, FFIGHT_LAYOUT, FFIGHTU_LAYOUT, GHOULS_LAYOUT, KNIGHTS_LAYOUT,
    KNIGHTSJ_LAYOUT, KNIGHTSU_LAYOUT, SF2_LAYOUT, SF2CE_LAYOUT, SF2CEEA_LAYOUT, SF2CET_LAYOUT,
    SF2CEUA_LAYOUT, SF2CEUC_LAYOUT, SF2UA_LAYOUT, STRIDER_LAYOUT, THREE_WONDERS_LAYOUT,
    THREE_WONDERSU_LAYOUT, WILLOW_LAYOUT, WILLOWU_LAYOUT, WILLOWUO_LAYOUT, WOF_LAYOUT, WOFU_LAYOUT,
    layout_by_id,
};

/// Highest reviewed engineering status and its evidence for one exact CPS-1
/// media layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps1DevelopmentAssessment {
    layout: &'static CpsLayout,
    highest_status: Cps1DevelopmentStatus,
    evidence: &'static [Cps1DevelopmentEvidence],
}

impl Cps1DevelopmentAssessment {
    pub const fn set_id(self) -> &'static str {
        self.layout.id
    }

    pub const fn highest_status(self) -> Cps1DevelopmentStatus {
        self.highest_status
    }

    pub const fn evidence(self) -> &'static [Cps1DevelopmentEvidence] {
        self.evidence
    }

    pub const fn supports(self, status: Cps1DevelopmentStatus) -> bool {
        self.highest_status.supports(status)
    }

    pub const fn media_identified(self) -> bool {
        self.supports(Cps1DevelopmentStatus::MediaIdentified)
    }

    pub const fn boot_observed(self) -> bool {
        self.supports(Cps1DevelopmentStatus::BootObserved)
    }

    pub const fn gameplay_verified(self) -> bool {
        self.supports(Cps1DevelopmentStatus::GameplayVerified)
    }

    pub const fn oracle_equivalent_or_better(self) -> bool {
        self.supports(Cps1DevelopmentStatus::OracleEquivalentOrBetter)
    }

    pub const fn release_reviewed(self) -> bool {
        self.supports(Cps1DevelopmentStatus::ReleaseReviewed)
    }

    pub const fn layout(self) -> &'static CpsLayout {
        self.layout
    }
}

const SF2_EVIDENCE: &[Cps1DevelopmentEvidence] = &[
    Cps1DevelopmentEvidence::new(
        "cps1.media.sf2.strict-manifest.v1",
        Cps1DevelopmentStatus::MediaIdentified,
        Cps1EvidenceDimension::MediaIdentity,
        "crates/lgemu-cps/src/romdb/sets/sf2.rs",
    ),
    Cps1DevelopmentEvidence::new(
        "cps1.boot.sf2.strict-diagnostic-contract.v1",
        Cps1DevelopmentStatus::BootObserved,
        Cps1EvidenceDimension::LocalRuntime,
        "test_roms/README.md",
    ),
];

const SF2UA_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.sf2ua.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/sf2.rs",
)];

const CPS1_1941_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.1941.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/cps1_1941.rs",
)];

const CPS1_1941R1_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.1941r1.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/cps1_1941.rs",
)];

const CPS1_1941U_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.1941u.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/cps1_1941.rs",
)];

const DINO_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.dino.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/dino.rs",
)];

const DINOJ_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.dinoj.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/dino.rs",
)];

const DINOA_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.dinoa.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/dino.rs",
)];

const DINOU_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.dinou.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/dino.rs",
)];

const THREE_WONDERS_EVIDENCE: &[Cps1DevelopmentEvidence] = &[
    Cps1DevelopmentEvidence::new(
        "cps1.media.3wonders.strict-manifest.v1",
        Cps1DevelopmentStatus::MediaIdentified,
        Cps1EvidenceDimension::MediaIdentity,
        "crates/lgemu-cps/src/romdb/sets/three_wonders.rs",
    ),
    Cps1DevelopmentEvidence::new(
        "cps1.boot.3wonders.real-input.v1",
        Cps1DevelopmentStatus::BootObserved,
        Cps1EvidenceDimension::LocalRuntime,
        "crates/lgemu-cps/tests/three_wonders_boot_test.rs",
    ),
];

const WILLOW_EVIDENCE: &[Cps1DevelopmentEvidence] = &[
    Cps1DevelopmentEvidence::new(
        "cps1.media.willow.strict-manifest.v1",
        Cps1DevelopmentStatus::MediaIdentified,
        Cps1EvidenceDimension::MediaIdentity,
        "crates/lgemu-cps/src/romdb/sets/willow.rs",
    ),
    Cps1DevelopmentEvidence::new(
        "cps1.boot.willow.real-input.v1",
        Cps1DevelopmentStatus::BootObserved,
        Cps1EvidenceDimension::LocalRuntime,
        "crates/lgemu-cps/tests/willow_boot_test.rs",
    ),
];

const WOF_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.wof.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/wof.rs",
)];

const WOFU_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.wofu.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/wof.rs",
)];

const THREE_WONDERSU_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.3wondersu.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/three_wonders.rs",
)];

const WILLOWUO_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.willowuo.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/willow.rs",
)];

const WILLOWU_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.willowu.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/willow.rs",
)];

const CAPTCOMM_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.captcomm.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/captcomm.rs",
)];

const CAPTCOMMJR1_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.captcommjr1.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/captcomm.rs",
)];

const CAPTCOMMR1_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.captcommr1.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/captcomm.rs",
)];

const CAPTCOMMJ_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.captcommj.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/captcomm.rs",
)];

const CAPTCOMMU_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.captcommu.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/captcomm.rs",
)];

const FFIGHT_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.ffight.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/ffight.rs",
)];

const FFIGHTU_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.ffightu.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/ffight.rs",
)];

const KNIGHTS_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.knights.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/knights.rs",
)];

const KNIGHTSJ_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.knightsj.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/knights.rs",
)];

const KNIGHTSU_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.knightsu.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/knights.rs",
)];

const STRIDER_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.strider.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/strider.rs",
)];

const GHOULS_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.ghouls.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/ghouls.rs",
)];

const SF2CE_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.sf2ce.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/sf2ce.rs",
)];

const SF2CET_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.sf2cet.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/sf2ce.rs",
)];

const SF2CEUC_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.sf2ceuc.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/sf2ce.rs",
)];

const SF2CEEA_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.sf2ceea.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/sf2ce.rs",
)];

const SF2CEUA_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.sf2ceua.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/sf2ce.rs",
)];

const DYNWAR_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.dynwar.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/dynwar.rs",
)];

const UNSQUAD_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.unsquad.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/unsquad.rs",
)];

const MERCS_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.mercs.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/mercs.rs",
)];

const MERCSUR1_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.mercsur1.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/mercs.rs",
)];

const MERCSU_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.mercsu.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/mercs.rs",
)];

const MSWORD_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.msword.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/msword.rs",
)];

const MSWORDR1_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.mswordr1.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/msword.rs",
)];

const MSWORDU_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.mswordu.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/msword.rs",
)];

const MTWINS_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.mtwins.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/mtwins.rs",
)];

const NEMO_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.nemo.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/nemo.rs",
)];

const NEMOR1_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.nemor1.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/nemo.rs",
)];

const CAWING_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.cawing.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/cawing.rs",
)];

const KOD_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.kod.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/kod.rs",
)];

const KODU_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.kodu.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/kod.rs",
)];

const VARTH_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.varth.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/varth.rs",
)];

const VARTHR1_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.varthr1.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/varth.rs",
)];

const SF2HF_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.sf2hf.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/sf2hf.rs",
)];

const SF2HFU_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.sf2hfu.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/sf2hf.rs",
)];

const MEGAMAN_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.megaman.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/megaman.rs",
)];

const PNICKJ_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.pnickj.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/pnickj.rs",
)];

const POKONYAN_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.pokonyan.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/pokonyan.rs",
)];

const FORGOTTN_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.forgottn.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/forgottn.rs",
)];

const PANG3_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.pang3.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/pang3.rs",
)];

const QAD_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.qad.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/qad.rs",
)];

const QTONO2J_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.qtono2j.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/qtono2j.rs",
)];

const WOFCH_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.wofch.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/wofch.rs",
)];

const PUNISHER_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.punisher.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/punisher.rs",
)];

const PUNISHERH_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.punisherh.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/punisher.rs",
)];

const SLAMMAST_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.slammast.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/slammast.rs",
)];

const SLAMMASTU_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.slammastu.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/slammast.rs",
)];

const MBOMBRD_EVIDENCE: &[Cps1DevelopmentEvidence] = &[Cps1DevelopmentEvidence::new(
    "cps1.media.mbombrd.strict-manifest.v1",
    Cps1DevelopmentStatus::MediaIdentified,
    Cps1EvidenceDimension::MediaIdentity,
    "crates/lgemu-cps/src/romdb/sets/mbombrd.rs",
)];

const CPS1_DEVELOPMENT_ASSESSMENTS: &[Cps1DevelopmentAssessment] = &[
    Cps1DevelopmentAssessment {
        layout: &SF2_LAYOUT,
        highest_status: Cps1DevelopmentStatus::BootObserved,
        evidence: SF2_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &SF2UA_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: SF2UA_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &CPS1_1941_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: CPS1_1941_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &CPS1_1941R1_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: CPS1_1941R1_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &CPS1_1941U_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: CPS1_1941U_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &DINO_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: DINO_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &DINOJ_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: DINOJ_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &DINOA_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: DINOA_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &DINOU_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: DINOU_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &THREE_WONDERS_LAYOUT,
        highest_status: Cps1DevelopmentStatus::BootObserved,
        evidence: THREE_WONDERS_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &THREE_WONDERSU_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: THREE_WONDERSU_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &WILLOW_LAYOUT,
        highest_status: Cps1DevelopmentStatus::BootObserved,
        evidence: WILLOW_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &WILLOWUO_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: WILLOWUO_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &WILLOWU_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: WILLOWU_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &WOF_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: WOF_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &WOFU_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: WOFU_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &CAPTCOMM_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: CAPTCOMM_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &CAPTCOMMJR1_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: CAPTCOMMJR1_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &CAPTCOMMR1_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: CAPTCOMMR1_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &CAPTCOMMJ_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: CAPTCOMMJ_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &CAPTCOMMU_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: CAPTCOMMU_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &FFIGHT_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: FFIGHT_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &FFIGHTU_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: FFIGHTU_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &KNIGHTS_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: KNIGHTS_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &KNIGHTSJ_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: KNIGHTSJ_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &KNIGHTSU_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: KNIGHTSU_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &STRIDER_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: STRIDER_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &GHOULS_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: GHOULS_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &SF2CE_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: SF2CE_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &SF2CET_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: SF2CET_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &SF2CEUC_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: SF2CEUC_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &SF2CEEA_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: SF2CEEA_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &SF2CEUA_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: SF2CEUA_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::DYNWAR_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: DYNWAR_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::UNSQUAD_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: UNSQUAD_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::MERCS_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: MERCS_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::MERCSUR1_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: MERCSUR1_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::MERCSU_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: MERCSU_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::MSWORD_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: MSWORD_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::MSWORDR1_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: MSWORDR1_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::MSWORDU_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: MSWORDU_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::MTWINS_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: MTWINS_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::NEMO_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: NEMO_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::NEMOR1_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: NEMOR1_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::CAWING_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: CAWING_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::KOD_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: KOD_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::KODU_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: KODU_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::VARTH_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: VARTH_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::VARTHR1_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: VARTHR1_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::SF2HF_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: SF2HF_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::SF2HFU_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: SF2HFU_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::MEGAMAN_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: MEGAMAN_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::PNICKJ_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: PNICKJ_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::POKONYAN_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: POKONYAN_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::FORGOTTN_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: FORGOTTN_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::PANG3_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: PANG3_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::QAD_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: QAD_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::QTONO2J_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: QTONO2J_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::WOFCH_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: WOFCH_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::PUNISHER_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: PUNISHER_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::PUNISHERH_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: PUNISHERH_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::SLAMMAST_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: SLAMMAST_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::SLAMMASTU_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: SLAMMASTU_EVIDENCE,
    },
    Cps1DevelopmentAssessment {
        layout: &crate::romdb::MBOMBRD_LAYOUT,
        highest_status: Cps1DevelopmentStatus::MediaIdentified,
        evidence: MBOMBRD_EVIDENCE,
    },
];

/// Returns the complete exact-set CPS-1 engineering record in stable compiled
/// order. Consumers must not use this table to authorize player launches.
pub const fn cps1_development_assessments() -> &'static [Cps1DevelopmentAssessment] {
    CPS1_DEVELOPMENT_ASSESSMENTS
}

/// Looks up an exact CPS-1 development record.
pub fn cps1_development_assessment(set_id: &str) -> Option<&'static Cps1DevelopmentAssessment> {
    CPS1_DEVELOPMENT_ASSESSMENTS
        .iter()
        .find(|assessment| assessment.set_id().eq_ignore_ascii_case(set_id))
}

/// Requires an engineering record to have reached a requested development
/// status. This API is for diagnostics and release review only.
pub fn require_cps1_development_status(
    set_id: &str,
    status: Cps1DevelopmentStatus,
) -> Result<&'static Cps1DevelopmentAssessment, Cps1DevelopmentAssessmentError> {
    let assessment = cps1_development_assessment(set_id).ok_or_else(|| {
        Cps1DevelopmentAssessmentError::new(
            set_id,
            status,
            None,
            Cps1DevelopmentAssessmentErrorKind::UnknownSet,
        )
    })?;
    if !assessment.supports(status) {
        return Err(Cps1DevelopmentAssessmentError::new(
            assessment.set_id(),
            status,
            Some(assessment.highest_status),
            Cps1DevelopmentAssessmentErrorKind::StatusUnavailable,
        ));
    }
    if status.rank() >= Cps1DevelopmentStatus::BootObserved.rank()
        && !assessment
            .layout()
            .runtime_profile
            .is_supported_by_current_core()
    {
        return Err(Cps1DevelopmentAssessmentError::new(
            assessment.set_id(),
            status,
            Some(assessment.highest_status),
            Cps1DevelopmentAssessmentErrorKind::RuntimeProfileUnsupported,
        ));
    }
    Ok(assessment)
}

/// Checks the narrow, player-facing technical boundary for a registered CPS-1
/// layout. It intentionally does not inspect development evidence or external
/// oracle state.
pub fn require_cps1_local_launch_support(
    set_id: &str,
) -> Result<&'static CpsLayout, Cps1LaunchSupportError> {
    let layout = layout_by_id(set_id).ok_or_else(|| Cps1LaunchSupportError::UnknownSet {
        set_id: set_id.to_owned(),
    })?;
    if !layout.runtime_profile.is_supported_by_current_core() {
        return Err(Cps1LaunchSupportError::RuntimeProfileUnsupported {
            set_id: layout.id.to_owned(),
        });
    }
    Ok(layout)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cps1DevelopmentAssessmentErrorKind {
    UnknownSet,
    StatusUnavailable,
    RuntimeProfileUnsupported,
}

/// Stable failure returned only by an engineering-status query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cps1DevelopmentAssessmentError {
    set_id: String,
    required: Cps1DevelopmentStatus,
    available: Option<Cps1DevelopmentStatus>,
    kind: Cps1DevelopmentAssessmentErrorKind,
}

impl Cps1DevelopmentAssessmentError {
    fn new(
        set_id: &str,
        required: Cps1DevelopmentStatus,
        available: Option<Cps1DevelopmentStatus>,
        kind: Cps1DevelopmentAssessmentErrorKind,
    ) -> Self {
        Self {
            set_id: set_id.to_owned(),
            required,
            available,
            kind,
        }
    }

    pub fn set_id(&self) -> &str {
        &self.set_id
    }

    pub const fn required(&self) -> Cps1DevelopmentStatus {
        self.required
    }

    pub const fn available(&self) -> Option<Cps1DevelopmentStatus> {
        self.available
    }

    pub const fn kind(&self) -> Cps1DevelopmentAssessmentErrorKind {
        self.kind
    }

    pub const fn code(&self) -> &'static str {
        match self.kind {
            Cps1DevelopmentAssessmentErrorKind::UnknownSet => "CPS1_DEVELOPMENT_SET_UNKNOWN",
            Cps1DevelopmentAssessmentErrorKind::StatusUnavailable => {
                "CPS1_DEVELOPMENT_STATUS_UNAVAILABLE"
            }
            Cps1DevelopmentAssessmentErrorKind::RuntimeProfileUnsupported => {
                "CPS1_RUNTIME_PROFILE_UNSUPPORTED"
            }
        }
    }
}

impl fmt::Display for Cps1DevelopmentAssessmentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.available {
            Some(available) => write!(
                formatter,
                "{}: CPS-1 development case {} requires {} but only {} is recorded",
                self.code(),
                self.set_id,
                self.required.code(),
                available.code()
            ),
            None => write!(
                formatter,
                "{}: CPS-1 development case {} has no record for {}",
                self.code(),
                self.set_id,
                self.required.code()
            ),
        }
    }
}

impl std::error::Error for Cps1DevelopmentAssessmentError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cps1LaunchSupportError {
    UnknownSet { set_id: String },
    RuntimeProfileUnsupported { set_id: String },
}

impl Cps1LaunchSupportError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::UnknownSet { .. } => "CPS1_LAUNCH_LAYOUT_UNKNOWN",
            Self::RuntimeProfileUnsupported { .. } => "CPS1_RUNTIME_PROFILE_UNSUPPORTED",
        }
    }
}

impl fmt::Display for Cps1LaunchSupportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownSet { set_id } => write!(
                formatter,
                "{}: CPS-1 layout {set_id} is not registered",
                self.code()
            ),
            Self::RuntimeProfileUnsupported { set_id } => write!(
                formatter,
                "{}: CPS-1 layout {set_id} requires an unsupported runtime profile",
                self.code()
            ),
        }
    }
}

impl std::error::Error for Cps1LaunchSupportError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romdb::{DEFAULT_CPS_RUNTIME_PROFILE, registered_layouts};
    use std::collections::HashSet;

    const REGISTERED_SET_IDS: [&str; 64] = [
        "sf2",
        "sf2ua",
        "1941",
        "1941r1",
        "1941u",
        "dino",
        "3wonders",
        "willow",
        "wof",
        "captcomm",
        "ffight",
        "ffightu",
        "knights",
        "strider",
        "ghouls",
        "sf2ce",
        "dynwar",
        "unsquad",
        "mercs",
        "msword",
        "mtwins",
        "nemo",
        "cawing",
        "kod",
        "varth",
        "sf2hf",
        "megaman",
        "pnickj",
        "pokonyan",
        "forgottn",
        "pang3",
        "qad",
        "qtono2j",
        "wofch",
        "punisher",
        "slammast",
        "mbombrd",
        "willowu",
        "mercsu",
        "mswordu",
        "nemor1",
        "kodu",
        "captcommu",
        "knightsu",
        "sf2ceua",
        "willowuo",
        "mercsur1",
        "3wondersu",
        "captcommj",
        "knightsj",
        "sf2hfu",
        "dinou",
        "wofu",
        "slammastu",
        "punisherh",
        "sf2ceea",
        "sf2ceuc",
        "sf2cet",
        "dinoa",
        "dinoj",
        "captcommr1",
        "captcommjr1",
        "mswordr1",
        "varthr1",
    ];

    /// MAME cps1.cpp clones whose ROM_START differs from the parent only in program ROMs
    /// (same machine, input ports, init, CPS-B config and ROM_LOAD layout).
    const PROGRAM_ONLY_CLONES: &[(&str, &str, &[&str])] = &[
        ("willowu", "willow", &["wlu_30.11f", "35.11h"]),
        (
            "mercsu",
            "mercs",
            &["so2_30a.11f", "so2_35a.11h", "so2_31a.12f", "so2_36a.12h"],
        ),
        (
            "mswordu",
            "msword",
            &["msu_30.11f", "msu_35.11h", "msu_31.12f", "msu_36.12h"],
        ),
        (
            "nemor1",
            "nemo",
            &["nme_30.11f", "nme_35.11h", "nme_31.12f", "nme_36.12h"],
        ),
        (
            "kodu",
            "kod",
            &["kdu_30b.11e", "kdu_37b.11f", "kdu_31b.12e", "kdu_38b.12f"],
        ),
        (
            "captcommu",
            "captcomm",
            &["ccu_23b.8f", "ccu_22c.7f", "ccu_24b.9e", "ccu_28b.9f"],
        ),
        ("knightsu", "knights", &["kr_23u.8f"]),
        ("sf2ceua", "sf2ce", &["s92u_23a.8f", "s92_22a.7f"]),
        ("willowuo", "willow", &["wlu_30.11f", "wlu_35.11h"]),
        ("mercsur1", "mercs", &["so2_35.11h"]),
        (
            "3wondersu",
            "3wonders",
            &[
                "rtu_30a.11f",
                "rtu_35a.11h",
                "rtu_31a.12f",
                "rtu_36a.12h",
                "rtu_29a.10f",
                "rtu_34a.10h",
            ],
        ),
        ("captcommj", "captcomm", &["ccj_23f.8f"]),
        ("knightsj", "knights", &["kr_23j.8f"]),
        ("sf2hfu", "sf2hf", &["s2tu_23.8f"]),
        ("dinou", "dino", &["cdu_23a.8f", "cdu_22a.7f"]),
        ("wofu", "wof", &["tk2u_23c.8f", "tk2u_22c.7f"]),
        ("slammastu", "slammast", &["mbu_23e.8f", "mbu_20a.5f"]),
        (
            "punisherh",
            "punisher",
            &[
                "psh_26.11e",
                "psh_30.11f",
                "psh_27.12e",
                "psh_31.12f",
                "psh_24.9e",
                "psh_28.9f",
                "psh_25.10e",
                "psh_29.10f",
            ],
        ),
        ("sf2ceea", "sf2ce", &["s92e_23a.8f", "s92_22a.7f"]),
        ("sf2ceuc", "sf2ce", &["s92u_23c.8f", "s92_22c.7f"]),
        ("sf2cet", "sf2ce", &["s92t_23a.8f", "s92_22a.7f"]),
        ("dinoa", "dino", &["cdt_23.8f", "cdt_22.7f", "cdt_21.6f"]),
        ("dinoj", "dino", &["cdj_23a.8f", "cdj_22a.7f"]),
        (
            "captcommr1",
            "captcomm",
            &["cce_23d.8f", "cc_22d.7f", "cc_24d.9e", "cc_28d.9f"],
        ),
        (
            "captcommjr1",
            "captcomm",
            &["ccj_23b.8f", "ccj_22c.7f", "ccj_24b.9e", "ccj_28b.9f"],
        ),
        (
            "mswordr1",
            "msword",
            &["ms_30.11f", "ms_35.11h", "ms_31.12f", "ms_36.12h"],
        ),
        (
            "varthr1",
            "varth",
            &[
                "vae_30a.11f",
                "vae_35a.11h",
                "vae_31a.12f",
                "vae_36a.12h",
                "vae_28a.9f",
                "vae_33a.9h",
                "vae_29a.10f",
                "vae_34a.10h",
            ],
        ),
    ];

    #[test]
    fn program_only_clones_swap_exactly_the_mame_program_files() {
        for (clone_id, parent_id, swapped) in PROGRAM_ONLY_CLONES {
            let clone = crate::romdb::layout_by_id(clone_id)
                .unwrap_or_else(|| panic!("{clone_id} must be registered"));
            let parent = crate::romdb::layout_by_id(parent_id)
                .unwrap_or_else(|| panic!("{parent_id} must be registered"));
            assert_eq!(clone.parent, Some(*parent_id), "{clone_id}");
            assert_eq!(clone.board, parent.board, "{clone_id}");
            assert_eq!(clone.member_scope, parent.member_scope, "{clone_id}");
            assert_eq!(clone.runtime_profile, parent.runtime_profile, "{clone_id}");
            assert_eq!(clone.regions, parent.regions, "{clone_id}");
            assert_eq!(clone.files.len(), parent.files.len(), "{clone_id}");
            let mut differing = Vec::new();
            for (c, p) in clone.files.iter().zip(parent.files) {
                assert_eq!(c.len, p.len, "{clone_id} {}", c.name);
                assert_eq!(c.loads, p.loads, "{clone_id} {}", c.name);
                if c.name == p.name {
                    assert_eq!(
                        (c.crc32, c.sha1),
                        (p.crc32, p.sha1),
                        "{clone_id} {}",
                        c.name
                    );
                } else {
                    assert_ne!(c.crc32, p.crc32, "{clone_id} {}", c.name);
                    assert_ne!(c.sha1, p.sha1, "{clone_id} {}", c.name);
                    differing.push(c.name);
                }
            }
            assert_eq!(differing, *swapped, "{clone_id}");
        }
    }

    #[test]
    fn development_registry_covers_every_exact_layout_without_claiming_oracle_completion() {
        let layout_ids = registered_layouts()
            .iter()
            .map(|layout| layout.id)
            .collect::<HashSet<_>>();
        let assessment_ids = cps1_development_assessments()
            .iter()
            .map(|assessment| assessment.set_id())
            .collect::<HashSet<_>>();

        assert_eq!(layout_ids.len(), registered_layouts().len());
        assert_eq!(assessment_ids.len(), cps1_development_assessments().len());
        assert_eq!(layout_ids, assessment_ids);
        assert_eq!(layout_ids, REGISTERED_SET_IDS.into_iter().collect());

        for layout in registered_layouts() {
            let assessment = cps1_development_assessment(layout.id)
                .unwrap_or_else(|| panic!("missing development assessment {}", layout.id));
            assert!(assessment.media_identified());
            assert!(!assessment.evidence().is_empty());
            assert!(!assessment.oracle_equivalent_or_better());
            assert!(!assessment.release_reviewed());
        }
    }

    #[test]
    fn assessment_evidence_obeys_the_shared_development_standard() {
        let mut evidence_ids = HashSet::new();
        for assessment in cps1_development_assessments() {
            assert!(
                assessment
                    .evidence()
                    .iter()
                    .all(|evidence| assessment.supports(evidence.supports()))
            );
            assert!(
                assessment
                    .evidence()
                    .iter()
                    .any(|evidence| evidence.supports() == assessment.highest_status())
            );
            validate_rom_development_evidence(assessment.highest_status(), assessment.evidence())
                .unwrap_or_else(|error| {
                    panic!(
                        "CPS-1 development evidence for {} violates the shared contract: {error}",
                        assessment.set_id()
                    )
                });
            for evidence in assessment.evidence() {
                assert!(
                    evidence_ids.insert(evidence.id()),
                    "duplicate evidence ID {}",
                    evidence.id()
                );
            }
        }
    }

    #[test]
    fn development_status_queries_remain_separate_from_launch_support() {
        let unknown =
            require_cps1_development_status("unknown", Cps1DevelopmentStatus::MediaIdentified)
                .unwrap_err();
        assert_eq!(unknown.code(), "CPS1_DEVELOPMENT_SET_UNKNOWN");

        let incomplete = require_cps1_development_status(
            "1941",
            Cps1DevelopmentStatus::OracleEquivalentOrBetter,
        )
        .unwrap_err();
        assert_eq!(incomplete.code(), "CPS1_DEVELOPMENT_STATUS_UNAVAILABLE");
        assert_eq!(
            incomplete.available(),
            Some(Cps1DevelopmentStatus::MediaIdentified)
        );

        let launch_layout = require_cps1_local_launch_support("1941").unwrap();
        assert_eq!(launch_layout.id, "1941");
        assert!(launch_layout.runtime_profile.is_supported_by_current_core());
    }

    #[test]
    fn launch_support_preserves_current_core_profile_boundaries() {
        let unknown = require_cps1_local_launch_support("unknown").unwrap_err();
        assert_eq!(unknown.code(), "CPS1_LAUNCH_LAYOUT_UNKNOWN");

        for set_id in ["dino", "wof"] {
            let layout = require_cps1_local_launch_support(set_id).unwrap();
            assert_eq!(layout.id, set_id);
        }

        let ffight = require_cps1_local_launch_support("ffight").unwrap();
        let captcomm = require_cps1_local_launch_support("captcomm").unwrap();
        assert_eq!(captcomm.id, "captcomm");
        let knights = require_cps1_local_launch_support("knights").unwrap();
        assert_eq!(knights.id, "knights");
        assert_eq!(ffight.id, "ffight");
        assert!(!DEFAULT_CPS_RUNTIME_PROFILE.is_supported_by_current_core());
    }
}
