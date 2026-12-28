//! CD-set research profiles: CD BIOS + erased (0xFF) SIMM flash, filled by the BIOS installer from CD.
//! The archive is synthetic: callers provide a zip containing the CD BIOS and erased SIMM lanes
//! (see `cps3_cd_erased_simm_members`). Research only.

use crate::no_cd_research::{
    Cps3NoCdProfileDefinition, Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError,
    Cps3NoCdSimmMember, build_no_cd_research_board_manifest,
};

/// SHA-1 of one erased 2 MiB flash lane.
pub const CPS3_ERASED_SIMM_LANE_SHA1: &str = "ba59caac5f5a80fc52c507d8a47f322a380aa9a1";
pub const CPS3_SIMM_LANE_BYTES: usize = 2 * 1024 * 1024;

const SFIII_CD_SIMMS: [Cps3NoCdSimmMember; 22] = [
    Cps3NoCdSimmMember::new(1, 0, "erased/sfiii-simm1.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(1, 1, "erased/sfiii-simm1.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(1, 2, "erased/sfiii-simm1.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(1, 3, "erased/sfiii-simm1.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 0, "erased/sfiii-simm3.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 1, "erased/sfiii-simm3.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 2, "erased/sfiii-simm3.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 3, "erased/sfiii-simm3.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 4, "erased/sfiii-simm3.4", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 5, "erased/sfiii-simm3.5", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 6, "erased/sfiii-simm3.6", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 7, "erased/sfiii-simm3.7", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 0, "erased/sfiii-simm4.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 1, "erased/sfiii-simm4.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 2, "erased/sfiii-simm4.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 3, "erased/sfiii-simm4.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 4, "erased/sfiii-simm4.4", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 5, "erased/sfiii-simm4.5", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 6, "erased/sfiii-simm4.6", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 7, "erased/sfiii-simm4.7", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 0, "erased/sfiii-simm5.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 1, "erased/sfiii-simm5.1", CPS3_ERASED_SIMM_LANE_SHA1),
];
const SFIII_CD_DEFINITION: Cps3NoCdProfileDefinition = Cps3NoCdProfileDefinition {
    manifest_id: "sfiiij.cps3.cd-research",
    manifest_revision: 1,
    selected_set_id: "sfiiij",
    archive_id: "sfiii",
    archive_file_name: "sfiii.zip",
    boot_flash_member_path: "sfiii_japan.29f400.u2",
    boot_flash_sha1: "c3e83ace7121d32da729162662ec6b5285a31211",
    simm_members: &SFIII_CD_SIMMS,
};

pub fn sfiiij_cd_research_board_manifest()
-> Result<Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError> {
    build_no_cd_research_board_manifest(&SFIII_CD_DEFINITION)
}

const SFIII2_CD_SIMMS: [Cps3NoCdSimmMember; 32] = [
    Cps3NoCdSimmMember::new(1, 0, "erased/sfiii2-simm1.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(1, 1, "erased/sfiii2-simm1.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(1, 2, "erased/sfiii2-simm1.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(1, 3, "erased/sfiii2-simm1.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(2, 0, "erased/sfiii2-simm2.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(2, 1, "erased/sfiii2-simm2.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(2, 2, "erased/sfiii2-simm2.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(2, 3, "erased/sfiii2-simm2.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 0, "erased/sfiii2-simm3.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 1, "erased/sfiii2-simm3.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 2, "erased/sfiii2-simm3.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 3, "erased/sfiii2-simm3.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 4, "erased/sfiii2-simm3.4", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 5, "erased/sfiii2-simm3.5", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 6, "erased/sfiii2-simm3.6", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 7, "erased/sfiii2-simm3.7", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 0, "erased/sfiii2-simm4.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 1, "erased/sfiii2-simm4.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 2, "erased/sfiii2-simm4.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 3, "erased/sfiii2-simm4.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 4, "erased/sfiii2-simm4.4", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 5, "erased/sfiii2-simm4.5", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 6, "erased/sfiii2-simm4.6", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 7, "erased/sfiii2-simm4.7", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 0, "erased/sfiii2-simm5.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 1, "erased/sfiii2-simm5.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 2, "erased/sfiii2-simm5.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 3, "erased/sfiii2-simm5.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 4, "erased/sfiii2-simm5.4", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 5, "erased/sfiii2-simm5.5", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 6, "erased/sfiii2-simm5.6", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 7, "erased/sfiii2-simm5.7", CPS3_ERASED_SIMM_LANE_SHA1),
];
const SFIII2_CD_DEFINITION: Cps3NoCdProfileDefinition = Cps3NoCdProfileDefinition {
    manifest_id: "sfiii2j.cps3.cd-research",
    manifest_revision: 1,
    selected_set_id: "sfiii2j",
    archive_id: "sfiii2",
    archive_file_name: "sfiii2.zip",
    boot_flash_member_path: "sfiii2_japan.29f400.u2",
    boot_flash_sha1: "a03cd63bcf52e4d57f7a598c8bc8e243694624ec",
    simm_members: &SFIII2_CD_SIMMS,
};

pub fn sfiii2j_cd_research_board_manifest()
-> Result<Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError> {
    build_no_cd_research_board_manifest(&SFIII2_CD_DEFINITION)
}

const SFIII3_CD_SIMMS: [Cps3NoCdSimmMember; 40] = [
    Cps3NoCdSimmMember::new(1, 0, "erased/sfiii3-simm1.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(1, 1, "erased/sfiii3-simm1.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(1, 2, "erased/sfiii3-simm1.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(1, 3, "erased/sfiii3-simm1.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(2, 0, "erased/sfiii3-simm2.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(2, 1, "erased/sfiii3-simm2.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(2, 2, "erased/sfiii3-simm2.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(2, 3, "erased/sfiii3-simm2.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 0, "erased/sfiii3-simm3.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 1, "erased/sfiii3-simm3.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 2, "erased/sfiii3-simm3.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 3, "erased/sfiii3-simm3.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 4, "erased/sfiii3-simm3.4", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 5, "erased/sfiii3-simm3.5", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 6, "erased/sfiii3-simm3.6", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(3, 7, "erased/sfiii3-simm3.7", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 0, "erased/sfiii3-simm4.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 1, "erased/sfiii3-simm4.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 2, "erased/sfiii3-simm4.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 3, "erased/sfiii3-simm4.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 4, "erased/sfiii3-simm4.4", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 5, "erased/sfiii3-simm4.5", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 6, "erased/sfiii3-simm4.6", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(4, 7, "erased/sfiii3-simm4.7", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 0, "erased/sfiii3-simm5.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 1, "erased/sfiii3-simm5.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 2, "erased/sfiii3-simm5.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 3, "erased/sfiii3-simm5.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 4, "erased/sfiii3-simm5.4", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 5, "erased/sfiii3-simm5.5", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 6, "erased/sfiii3-simm5.6", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(5, 7, "erased/sfiii3-simm5.7", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(6, 0, "erased/sfiii3-simm6.0", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(6, 1, "erased/sfiii3-simm6.1", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(6, 2, "erased/sfiii3-simm6.2", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(6, 3, "erased/sfiii3-simm6.3", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(6, 4, "erased/sfiii3-simm6.4", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(6, 5, "erased/sfiii3-simm6.5", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(6, 6, "erased/sfiii3-simm6.6", CPS3_ERASED_SIMM_LANE_SHA1),
    Cps3NoCdSimmMember::new(6, 7, "erased/sfiii3-simm6.7", CPS3_ERASED_SIMM_LANE_SHA1),
];
const SFIII3_CD_DEFINITION: Cps3NoCdProfileDefinition = Cps3NoCdProfileDefinition {
    manifest_id: "sfiii3j.cps3.cd-research",
    manifest_revision: 1,
    selected_set_id: "sfiii3j",
    archive_id: "sfiii3",
    archive_file_name: "sfiii3.zip",
    boot_flash_member_path: "sfiii3_japan.29f400.u2",
    boot_flash_sha1: "58559403c325454f8c8d3eb0f569a531aa22db26",
    simm_members: &SFIII3_CD_SIMMS,
};

pub fn sfiii3j_cd_research_board_manifest()
-> Result<Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError> {
    build_no_cd_research_board_manifest(&SFIII3_CD_DEFINITION)
}

/// Erased SIMM member paths (zip member names) the synthetic archive must contain.
pub fn cps3_cd_erased_simm_members(set_id: &str) -> Vec<&'static str> {
    let members: &[Cps3NoCdSimmMember] = match set_id {
        "sfiiij" => &SFIII_CD_SIMMS,
        "sfiii2j" => &SFIII2_CD_SIMMS,
        "sfiii3j" => &SFIII3_CD_SIMMS,
        _ => &[],
    };
    members.iter().map(|m| m.member_path).collect()
}

/// Research: a board manifest whose SIMMs are the persisted result of a CD install.
///
/// `lanes` is (slot, lane, sha1-hex) for each installed lane; the caller's archive must contain
/// them as `installed/<archive>-simm<slot>.<lane>` next to the CD BIOS. Strings are leaked (the
/// manifest machinery keeps `'static` definitions); call it a bounded number of times.
pub fn cps3_cd_installed_research_board_manifest(
    set_id: &str,
    lanes: &[(u8, u8, String)],
) -> Result<Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError> {
    let base = match set_id {
        "sfiiij" => &SFIII_CD_DEFINITION,
        "sfiii2j" => &SFIII2_CD_DEFINITION,
        _ => &SFIII3_CD_DEFINITION,
    };
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let members: Vec<Cps3NoCdSimmMember> = lanes
        .iter()
        .map(|(slot, lane, sha1)| {
            Cps3NoCdSimmMember::new(
                *slot,
                *lane,
                leak(format!("installed/{}-simm{slot}.{lane}", base.archive_id)),
                leak(sha1.clone()),
            )
        })
        .collect();
    let definition: &'static Cps3NoCdProfileDefinition =
        Box::leak(Box::new(Cps3NoCdProfileDefinition {
            manifest_id: leak(format!("{set_id}.cps3.cd-installed-research")),
            simm_members: Box::leak(members.into_boxed_slice()),
            ..*base
        }));
    build_no_cd_research_board_manifest(definition)
}
