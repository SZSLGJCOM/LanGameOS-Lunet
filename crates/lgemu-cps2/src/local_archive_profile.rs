//! Conservative local profile resolution for standard CPS-2 ZIP archives.
//!
//! The resolver consumes only an already verified [`crate::Cps2Media`] snapshot.
//! It does not reopen a path, inspect external emulator data, or create a product
//! launch route. Its structural rules cover the common word-swapped program,
//! graphics, Z80 and QSound layouts, plus a small set of source-defined SIMM
//! boards whose byte lanes cannot be inferred from filenames alone. Other
//! boards fail with a diagnostic rather than falling back to a guessed layout.
//! Merged archives may carry clone payloads in nested directories. A top-level
//! parent member wins over those nested variants; conflicting top-level or
//! nested-only members are deliberately not selected.

use crate::{
    Cps2BoardRevision, Cps2InputLayout, Cps2Media, Cps2PhysicalRomLoad, Cps2PhysicalRomMember,
    Cps2PhysicalSetProfile, Cps2ProgramProtection, Cps2Region, Cps2RegionRange, Cps2RequiredRegion,
    Cps2RequiredRegions, Cps2ResearchBoardManifest, armwar_research_board_manifest,
    armwaru_research_board_manifest, avsp_research_board_manifest, avspj_research_board_manifest,
    avspu_research_board_manifest, batcir_research_board_manifest, batcira_research_board_manifest,
    batcirj_research_board_manifest, choko_research_board_manifest, csclub_research_board_manifest,
    cybots_research_board_manifest, ddsom_research_board_manifest, ddtod_research_board_manifest,
    ddtodj_research_board_manifest, ddtodu_research_board_manifest,
    dimahoo_research_board_manifest, dimahoou_research_board_manifest,
    dstlk_research_board_manifest, dstlka_research_board_manifest, dstlku_research_board_manifest,
    ecofghtr_research_board_manifest, ecofghtru_research_board_manifest,
    gigawing_research_board_manifest, gigawingh_research_board_manifest,
    hsf2_research_board_manifest, hsf2a_research_board_manifest, jyangoku_research_board_manifest,
    megaman2_research_board_manifest, mmancp2u_research_board_manifest,
    mmatrix_research_board_manifest, mmatrixj_research_board_manifest,
    mpang_research_board_manifest, msh_research_board_manifest, mshvsf_research_board_manifest,
    mshvsfa_research_board_manifest, mshvsfu_research_board_manifest, mvsc_research_board_manifest,
    mvscu_research_board_manifest, nineteen_forty_four_j_research_board_manifest,
    nineteen_forty_four_research_board_manifest, nineteen_forty_four_u_research_board_manifest,
    nineteen_xx_research_board_manifest, nwarr_research_board_manifest,
    pfghtj_research_board_manifest, progeara_research_board_manifest,
    pzloop2_research_board_manifest, qndream_research_board_manifest,
    ringdest_research_board_manifest, ringdesta_research_board_manifest,
    ringdesth_research_board_manifest, sfa_research_board_manifest, sfa2_research_board_manifest,
    sfa3_research_board_manifest, sfa3u_research_board_manifest, sfz2al_research_board_manifest,
    sgemf_research_board_manifest, sgemfa_research_board_manifest, spf2t_research_board_manifest,
    ssf2_research_board_manifest, ssf2t_research_board_manifest, ssf2ta_research_board_manifest,
    ssf2tu_research_board_manifest, vhunt2_research_board_manifest, vsav_research_board_manifest,
    vsav2_research_board_manifest, vsava_research_board_manifest, vsavu_research_board_manifest,
    xmcota_research_board_manifest, xmcotau_research_board_manifest, xmvsf_research_board_manifest,
    xmvsfa_research_board_manifest,
};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::io::Cursor;
use zip::ZipArchive;

pub const CPS2_LOCAL_ARCHIVE_PROFILE_CONTRACT_ID: &str = "langameos.cps2.local-archive-profile.v1";

/// Why a local CPS-2 archive could not be mapped to the common board layout.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Cps2LocalArchiveProfileError {
    ArchiveMetadata(String),
    NoProgramCandidate {
        selected_set_id: String,
    },
    AmbiguousProgramCandidate {
        selected_set_id: String,
        candidates: Vec<String>,
    },
    MissingRequiredMember {
        role: &'static str,
        expected: String,
    },
    InvalidLayout(String),
}

impl Display for Cps2LocalArchiveProfileError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::ArchiveMetadata(reason) => {
                write!(
                    formatter,
                    "could not inspect verified CPS-2 ZIP metadata: {reason}"
                )
            }
            Self::NoProgramCandidate { selected_set_id } => write!(
                formatter,
                "CPS-2 local archive resolver found no standard program candidate for selected set {selected_set_id}"
            ),
            Self::AmbiguousProgramCandidate {
                selected_set_id,
                candidates,
            } => write!(
                formatter,
                "CPS-2 local archive resolver found multiple program candidates for {selected_set_id}: {}",
                candidates.join(", ")
            ),
            Self::MissingRequiredMember { role, expected } => {
                write!(
                    formatter,
                    "CPS-2 local archive is missing {role} member {expected}"
                )
            }
            Self::InvalidLayout(reason) => {
                write!(
                    formatter,
                    "CPS-2 local archive does not use a supported local layout: {reason}"
                )
            }
        }
    }
}

impl Error for Cps2LocalArchiveProfileError {}

/// Resolves a CPS-2 research manifest from one already verified local archive.
///
/// The layouts with an explicit physical profile retain that profile.
/// Other sets are admitted only when their archive uses the narrowly defined,
/// fully populated common CPS-2 placement rules implemented here. This is still a local
/// research/session boundary, not a product board registration.
pub fn local_archive_research_board_manifest(
    media: &Cps2Media,
) -> Result<Cps2ResearchBoardManifest, Cps2LocalArchiveProfileError> {
    if let Some(manifest) = explicit_manifest(media.selected_set_id()) {
        return manifest;
    }

    let inventory = ArchiveInventory::from_media(media)?;
    if let Some(manifest) = special_archive_manifest(media, &inventory) {
        return manifest;
    }

    let program = inventory.select_program(media.selected_set_id())?;
    let common_prefix = program.common_prefix();
    let graphics = inventory.graphics_layout(common_prefix, media.selected_set_id())?;
    let audio = inventory.audio_layout(common_prefix)?;
    let samples = inventory.qsound_samples(common_prefix, media.selected_set_id())?;

    let required_regions = Cps2RequiredRegions::new(
        program.required_region()?,
        graphics.required_region(),
        audio.required_region()?,
        Cps2RequiredRegion::complete(samples.total_bytes()?),
    );

    let mut members = Vec::new();
    program.append_members(&mut members)?;
    graphics.append_members(&mut members)?;
    audio.append_members(&mut members)?;
    samples.append_members(&mut members)?;

    local_archive_manifest(
        media,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        members,
        "cps2-standard-local-archive",
    )
}

fn local_archive_manifest(
    media: &Cps2Media,
    input_layout: Cps2InputLayout,
    required_regions: Cps2RequiredRegions,
    members: Vec<Cps2PhysicalRomMember>,
    board_revision: &'static str,
) -> Result<Cps2ResearchBoardManifest, Cps2LocalArchiveProfileError> {
    let set_id = media.selected_set_id();
    let profile_id = format!("{set_id}.cps2.local-archive");
    let physical = Cps2PhysicalSetProfile::new(
        &profile_id,
        set_id,
        media.selected_key_entry(),
        Cps2ProgramProtection::EncryptedOpcodes,
        input_layout,
        required_regions,
        members,
    )
    .map_err(Cps2LocalArchiveProfileError::InvalidLayout)?;
    let board_revision = Cps2BoardRevision::new(board_revision)
        .map_err(Cps2LocalArchiveProfileError::InvalidLayout)?;
    Cps2ResearchBoardManifest::new(profile_id, 1, physical, board_revision)
        .map_err(|error| Cps2LocalArchiveProfileError::InvalidLayout(error.to_string()))
}

fn explicit_manifest(
    selected_set_id: &str,
) -> Option<Result<Cps2ResearchBoardManifest, Cps2LocalArchiveProfileError>> {
    let manifest = match selected_set_id {
        "1944" => nineteen_forty_four_research_board_manifest(),
        "19xx" => nineteen_xx_research_board_manifest(),
        "armwar" => armwar_research_board_manifest(),
        "cybots" => cybots_research_board_manifest(),
        "ddsom" => ddsom_research_board_manifest(),
        "ddtod" => ddtod_research_board_manifest(),
        "dimahoo" => dimahoo_research_board_manifest(),
        "dstlk" => dstlk_research_board_manifest(),
        "gigawing" => gigawing_research_board_manifest(),
        "hsf2" => hsf2_research_board_manifest(),
        "msh" => msh_research_board_manifest(),
        "mshvsf" => mshvsf_research_board_manifest(),
        "nwarr" => nwarr_research_board_manifest(),
        "spf2t" => spf2t_research_board_manifest(),
        "qndream" => qndream_research_board_manifest(),
        "mvsc" => mvsc_research_board_manifest(),
        "sfa" => sfa_research_board_manifest(),
        "sfa2" => sfa2_research_board_manifest(),
        "sfa3" => sfa3_research_board_manifest(),
        "ssf2" => ssf2_research_board_manifest(),
        "ssf2t" => ssf2t_research_board_manifest(),
        "vhunt2" => vhunt2_research_board_manifest(),
        "vsav" => vsav_research_board_manifest(),
        "vsav2" => vsav2_research_board_manifest(),
        "xmcota" => xmcota_research_board_manifest(),
        "xmvsf" => xmvsf_research_board_manifest(),
        "avsp" => avsp_research_board_manifest(),
        "batcir" => batcir_research_board_manifest(),
        "choko" => choko_research_board_manifest(),
        "csclub" => csclub_research_board_manifest(),
        "ecofghtr" => ecofghtr_research_board_manifest(),
        "jyangoku" => jyangoku_research_board_manifest(),
        "mmancp2u" => mmancp2u_research_board_manifest(),
        "megaman2" => megaman2_research_board_manifest(),
        "mmatrix" => mmatrix_research_board_manifest(),
        "mpang" => mpang_research_board_manifest(),
        "progeara" => progeara_research_board_manifest(),
        "pzloop2" => pzloop2_research_board_manifest(),
        "ringdest" => ringdest_research_board_manifest(),
        "sfz2al" => sfz2al_research_board_manifest(),
        "sgemf" => sgemf_research_board_manifest(),
        "pfghtj" => pfghtj_research_board_manifest(),
        "vsava" => vsava_research_board_manifest(),
        "gigawingh" => gigawingh_research_board_manifest(),
        "1944u" => nineteen_forty_four_u_research_board_manifest(),
        "xmcotau" => xmcotau_research_board_manifest(),
        "dstlka" => dstlka_research_board_manifest(),
        "ssf2ta" => ssf2ta_research_board_manifest(),
        "ringdesth" => ringdesth_research_board_manifest(),
        "mshvsfa" => mshvsfa_research_board_manifest(),
        "batcirj" => batcirj_research_board_manifest(),
        "ecofghtru" => ecofghtru_research_board_manifest(),
        "ddtodu" => ddtodu_research_board_manifest(),
        "ssf2tu" => ssf2tu_research_board_manifest(),
        "avspj" => avspj_research_board_manifest(),
        "dstlku" => dstlku_research_board_manifest(),
        "ringdesta" => ringdesta_research_board_manifest(),
        "armwaru" => armwaru_research_board_manifest(),
        "xmvsfa" => xmvsfa_research_board_manifest(),
        "batcira" => batcira_research_board_manifest(),
        "vsavu" => vsavu_research_board_manifest(),
        "sgemfa" => sgemfa_research_board_manifest(),
        "avspu" => avspu_research_board_manifest(),
        "ddtodj" => ddtodj_research_board_manifest(),
        "mvscu" => mvscu_research_board_manifest(),
        "sfa3u" => sfa3u_research_board_manifest(),
        "hsf2a" => hsf2a_research_board_manifest(),
        "mmatrixj" => mmatrixj_research_board_manifest(),
        "1944j" => nineteen_forty_four_j_research_board_manifest(),
        "dimahoou" => dimahoou_research_board_manifest(),
        "mshvsfu" => mshvsfu_research_board_manifest(),
        _ => return None,
    };
    Some(manifest.map_err(|error| Cps2LocalArchiveProfileError::InvalidLayout(error.to_string())))
}

fn special_archive_manifest(
    media: &Cps2Media,
    inventory: &ArchiveInventory,
) -> Option<Result<Cps2ResearchBoardManifest, Cps2LocalArchiveProfileError>> {
    match media.selected_set_id() {
        "choko" => Some(choko_archive_manifest(media, inventory)),
        "csclub" => Some(csclub_archive_manifest(media, inventory)),
        "jyangoku" => Some(jyangoku_archive_manifest(media, inventory)),
        "mmancp2u" => Some(mmancp2u_archive_manifest(media, inventory)),
        "mpang" => Some(mpang_archive_manifest(media, inventory)),
        "progear" => Some(progear_archive_manifest(
            media,
            inventory,
            PROGEAR_PROGRAM_MEMBERS,
        )),
        "progeara" => Some(progear_archive_manifest(
            media,
            inventory,
            PROGEAR_ASIA_PROGRAM_MEMBERS,
        )),
        "progearj" => Some(progear_archive_manifest(
            media,
            inventory,
            PROGEAR_JAPAN_PROGRAM_MEMBERS,
        )),
        "pzloop2" => Some(pzloop2_archive_manifest(media, inventory)),
        _ => None,
    }
}

fn csclub_archive_manifest(
    media: &Cps2Media,
    inventory: &ArchiveInventory,
) -> Result<Cps2ResearchBoardManifest, Cps2LocalArchiveProfileError> {
    let program = inventory.select_program(media.selected_set_id())?;
    for member in &program.members {
        require_member_bytes(member, 0x8_0000, "Capcom Sports Club main CPU")?;
    }
    let prefix = program.common_prefix();
    let audio = inventory.audio_layout(prefix)?;
    let mut members = Vec::new();
    program.append_members(&mut members)?;

    for (lane, slots) in [
        [73_u8, 74, 75, 76],
        [63, 64, 65, 66],
        [83, 84, 85, 86],
        [93, 94, 95, 96],
    ]
    .into_iter()
    .enumerate()
    {
        for (segment, slot) in slots.into_iter().enumerate() {
            let member = inventory.required_exact_member(prefix, &slot.to_string(), "graphics")?;
            require_member_bytes(&member, 0x8_0000, "Capcom Sports Club graphics")?;
            let destination = 0x80_0000_u64
                .checked_add((segment as u64) * 0x20_0000)
                .and_then(|offset| offset.checked_add((lane as u64) * 2))
                .ok_or_else(|| {
                    Cps2LocalArchiveProfileError::InvalidLayout(
                        "Capcom Sports Club graphics destination overflows".to_owned(),
                    )
                })?;
            members.push(single_load(
                &member,
                Cps2Region::Graphics,
                destination,
                crate::Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
            ));
        }
    }

    audio.append_members(&mut members)?;
    let mut sample_offset = 0_u64;
    for slot in 51_u8..=58 {
        let member = inventory.required_exact_member(prefix, &slot.to_string(), "QSound sample")?;
        require_member_bytes(&member, 0x8_0000, "Capcom Sports Club QSound sample")?;
        members.push(single_load(
            &member,
            Cps2Region::QSoundSamples,
            sample_offset,
            crate::Cps2LoadTransform::WordSwap16,
        ));
        sample_offset = sample_offset.checked_add(member.bytes).ok_or_else(|| {
            Cps2LocalArchiveProfileError::InvalidLayout(
                "Capcom Sports Club QSound destination overflows".to_owned(),
            )
        })?;
    }

    let graphics_region = Cps2RequiredRegion::exact_ranges(
        0x100_0000,
        vec![region_range(
            0x80_0000,
            0x80_0000,
            "Capcom Sports Club graphics",
        )?],
    );
    let required_regions = Cps2RequiredRegions::new(
        program.required_region()?,
        graphics_region,
        audio.required_region()?,
        Cps2RequiredRegion::complete(usize::try_from(sample_offset).map_err(|_| {
            Cps2LocalArchiveProfileError::InvalidLayout(
                "Capcom Sports Club QSound region is too large".to_owned(),
            )
        })?),
    );
    local_archive_manifest(
        media,
        Cps2InputLayout::TwoPlayerThreeButtons,
        required_regions,
        members,
        "cps2-csclub-local-archive",
    )
}

const CHOKO_PROGRAM_MEMBERS: &[&str] = &["tkoj.03", "tkoj.04"];
const CHOKO_GRAPHICS_MEMBERS: &[&str] = &[
    "tkoj1_d.simm1",
    "tkoj1_c.simm1",
    "tkoj1_b.simm1",
    "tkoj1_a.simm1",
    "tkoj3_d.simm3",
    "tkoj3_c.simm3",
    "tkoj3_b.simm3",
    "tkoj3_a.simm3",
];
const CHOKO_QSOUND_MEMBERS: &[&str] = &["tkoj5_a.simm5", "tkoj5_b.simm5"];

const JYANGOKU_PROGRAM_MEMBERS: &[&str] = &["majj.03"];
const JYANGOKU_GRAPHICS_MEMBERS: &[&str] = &[
    "maj1_d.simm1",
    "maj1_c.simm1",
    "maj1_b.simm1",
    "maj1_a.simm1",
    "maj3_d.simm3",
    "maj3_c.simm3",
    "maj3_b.simm3",
    "maj3_a.simm3",
];
const JYANGOKU_QSOUND_MEMBERS: &[&str] = &["maj5_a.simm5", "maj5_b.simm5"];

const MMANCP2U_GRAPHICS_BANKS: [([&str; 4], usize); 4] = [
    (["rcm.73", "rcm.63", "rcm.83", "rcm.93"], 0x80_0000),
    (["rcm.74", "rcm.64", "rcm.84", "rcm.94"], 0xa0_0000),
    (["rcm.75", "rcm.65", "rcm.85", "rcm.95"], 0xc0_0000),
    (["rcm.76", "rcm.66", "rcm.86", "rcm.96"], 0xe0_0000),
];
const MMANCP2U_QSOUND_MEMBERS: [&str; 8] = [
    "rcm.51", "rcm.52", "rcm.53", "rcm.54", "rcm.55", "rcm.56", "rcm.57", "rcm.58",
];

#[derive(Clone, Copy)]
enum SimmQSoundLoad {
    ByteInterleaved,
    WordSwappedSequential,
}

struct SimmArchiveLayout {
    program_members: &'static [&'static str],
    graphics_members: &'static [&'static str],
    audio_prefix: &'static str,
    qsound_members: &'static [&'static str],
    qsound_load: SimmQSoundLoad,
    input_layout: Cps2InputLayout,
    board_revision: &'static str,
}

fn choko_archive_manifest(
    media: &Cps2Media,
    inventory: &ArchiveInventory,
) -> Result<Cps2ResearchBoardManifest, Cps2LocalArchiveProfileError> {
    simm_archive_manifest(
        media,
        inventory,
        SimmArchiveLayout {
            program_members: CHOKO_PROGRAM_MEMBERS,
            graphics_members: CHOKO_GRAPHICS_MEMBERS,
            audio_prefix: "tko",
            qsound_members: CHOKO_QSOUND_MEMBERS,
            qsound_load: SimmQSoundLoad::ByteInterleaved,
            input_layout: Cps2InputLayout::OnePlayerThreeButtons,
            board_revision: "cps2-choko-local-archive",
        },
    )
}

fn jyangoku_archive_manifest(
    media: &Cps2Media,
    inventory: &ArchiveInventory,
) -> Result<Cps2ResearchBoardManifest, Cps2LocalArchiveProfileError> {
    simm_archive_manifest(
        media,
        inventory,
        SimmArchiveLayout {
            program_members: JYANGOKU_PROGRAM_MEMBERS,
            graphics_members: JYANGOKU_GRAPHICS_MEMBERS,
            audio_prefix: "maj",
            qsound_members: JYANGOKU_QSOUND_MEMBERS,
            qsound_load: SimmQSoundLoad::ByteInterleaved,
            input_layout: Cps2InputLayout::OnePlayerTwoButtons,
            board_revision: "cps2-jyangoku-local-archive",
        },
    )
}

fn mmancp2u_archive_manifest(
    media: &Cps2Media,
    inventory: &ArchiveInventory,
) -> Result<Cps2ResearchBoardManifest, Cps2LocalArchiveProfileError> {
    let program = inventory.select_program(media.selected_set_id())?;
    let audio = inventory.audio_layout("rcm")?;
    let mut members = Vec::new();
    program.append_members(&mut members)?;

    let mut graphics_placements = Vec::with_capacity(MMANCP2U_GRAPHICS_BANKS.len());
    for (member_names, base) in MMANCP2U_GRAPHICS_BANKS {
        let graphics_members = member_names
            .into_iter()
            .map(|member_name| {
                let member = inventory.required_member(member_name, "Mega Man CPS-2 graphics")?;
                require_member_bytes(&member, 0x8_0000, "Mega Man CPS-2 graphics")?;
                Ok(member)
            })
            .collect::<Result<Vec<_>, Cps2LocalArchiveProfileError>>()?;
        graphics_placements.push(GraphicsBankPlacement {
            bank: GraphicsBank {
                members: graphics_members,
                bytes: 0x8_0000,
            },
            base,
        });
    }
    let graphics = GraphicsLayout::new(graphics_placements)?;
    graphics.append_members(&mut members)?;

    audio.append_members(&mut members)?;
    let mut qsound_bytes = 0_u64;
    for member_name in MMANCP2U_QSOUND_MEMBERS {
        let member = inventory.required_member(member_name, "Mega Man CPS-2 QSound sample")?;
        require_member_bytes(&member, 0x8_0000, "Mega Man CPS-2 QSound sample")?;
        members.push(single_load(
            &member,
            Cps2Region::QSoundSamples,
            qsound_bytes,
            crate::Cps2LoadTransform::WordSwap16,
        ));
        qsound_bytes = qsound_bytes.checked_add(member.bytes).ok_or_else(|| {
            Cps2LocalArchiveProfileError::InvalidLayout(
                "Mega Man CPS-2 QSound region length overflows u64".to_owned(),
            )
        })?;
    }
    let qsound_bytes = usize::try_from(qsound_bytes).map_err(|_| {
        Cps2LocalArchiveProfileError::InvalidLayout(
            "Mega Man CPS-2 QSound region is too large".to_owned(),
        )
    })?;

    let required_regions = Cps2RequiredRegions::new(
        program.required_region()?,
        graphics.required_region(),
        audio.required_region()?,
        Cps2RequiredRegion::complete(qsound_bytes),
    );
    local_archive_manifest(
        media,
        Cps2InputLayout::TwoPlayerSixButtons,
        required_regions,
        members,
        "cps2-mmancp2u-local-archive",
    )
}

const MPANG_PROGRAM_MEMBERS: &[&str] = &["mpne.03c", "mpne.04c"];
const MPANG_GRAPHICS_MEMBERS: &[&str] = &[
    "mpn-simm.01c",
    "mpn-simm.01d",
    "mpn-simm.01a",
    "mpn-simm.01b",
    "mpn-simm.03c",
    "mpn-simm.03d",
    "mpn-simm.03a",
    "mpn-simm.03b",
];
const MPANG_QSOUND_MEMBERS: &[&str] = &["mpn-simm.05a", "mpn-simm.05b"];

const PROGEAR_PROGRAM_MEMBERS: &[&str] = &["pgae.03", "pgae.04"];
const PROGEAR_ASIA_PROGRAM_MEMBERS: &[&str] = &["pgaa.03", "pgaa.04"];
const PROGEAR_JAPAN_PROGRAM_MEMBERS: &[&str] = &["pgaj.03", "pgaj.04"];
const PROGEAR_GRAPHICS_MEMBERS: &[&str] = &[
    "pga-simm.01c",
    "pga-simm.01d",
    "pga-simm.01a",
    "pga-simm.01b",
    "pga-simm.03c",
    "pga-simm.03d",
    "pga-simm.03a",
    "pga-simm.03b",
];
const PROGEAR_QSOUND_MEMBERS: &[&str] = &[
    "pga-simm.05a",
    "pga-simm.05b",
    "pga-simm.06a",
    "pga-simm.06b",
];

const PZLOOP2_PROGRAM_MEMBERS: &[&str] = &["pl2e.03", "pl2e.04", "pl2e.05", "pl2e.06"];
const PZLOOP2_GRAPHICS_MEMBERS: &[&str] = &[
    "pl2-simm.01c",
    "pl2-simm.01d",
    "pl2-simm.01a",
    "pl2-simm.01b",
    "pl2-simm.03c",
    "pl2-simm.03d",
    "pl2-simm.03a",
    "pl2-simm.03b",
];
const PZLOOP2_QSOUND_MEMBERS: &[&str] = &["pl2-simm.05a", "pl2-simm.05b"];

fn mpang_archive_manifest(
    media: &Cps2Media,
    inventory: &ArchiveInventory,
) -> Result<Cps2ResearchBoardManifest, Cps2LocalArchiveProfileError> {
    simm_archive_manifest(
        media,
        inventory,
        SimmArchiveLayout {
            program_members: MPANG_PROGRAM_MEMBERS,
            graphics_members: MPANG_GRAPHICS_MEMBERS,
            audio_prefix: "mpn",
            qsound_members: MPANG_QSOUND_MEMBERS,
            qsound_load: SimmQSoundLoad::WordSwappedSequential,
            input_layout: Cps2InputLayout::TwoPlayerOneButton,
            board_revision: "cps2-mpang-simm-local-archive",
        },
    )
}

fn progear_archive_manifest(
    media: &Cps2Media,
    inventory: &ArchiveInventory,
    program_members: &'static [&'static str],
) -> Result<Cps2ResearchBoardManifest, Cps2LocalArchiveProfileError> {
    simm_archive_manifest(
        media,
        inventory,
        SimmArchiveLayout {
            program_members,
            graphics_members: PROGEAR_GRAPHICS_MEMBERS,
            audio_prefix: "pga",
            qsound_members: PROGEAR_QSOUND_MEMBERS,
            qsound_load: SimmQSoundLoad::WordSwappedSequential,
            input_layout: Cps2InputLayout::TwoPlayerThreeButtons,
            board_revision: "cps2-progear-simm-local-archive",
        },
    )
}

fn pzloop2_archive_manifest(
    media: &Cps2Media,
    inventory: &ArchiveInventory,
) -> Result<Cps2ResearchBoardManifest, Cps2LocalArchiveProfileError> {
    simm_archive_manifest(
        media,
        inventory,
        SimmArchiveLayout {
            program_members: PZLOOP2_PROGRAM_MEMBERS,
            graphics_members: PZLOOP2_GRAPHICS_MEMBERS,
            audio_prefix: "pl2",
            qsound_members: PZLOOP2_QSOUND_MEMBERS,
            qsound_load: SimmQSoundLoad::WordSwappedSequential,
            input_layout: Cps2InputLayout::TwoPlayerOneButtonWithPaddles,
            board_revision: "cps2-pzloop2-simm-local-archive",
        },
    )
}

fn simm_archive_manifest(
    media: &Cps2Media,
    inventory: &ArchiveInventory,
    layout: SimmArchiveLayout,
) -> Result<Cps2ResearchBoardManifest, Cps2LocalArchiveProfileError> {
    let program = ProgramLayout {
        shared_prefix: layout.audio_prefix.to_owned(),
        members: layout
            .program_members
            .iter()
            .map(|member| inventory.required_member(member, "main CPU program"))
            .collect::<Result<Vec<_>, _>>()?,
    };
    for member in &program.members {
        require_member_bytes(member, 0x8_0000, "SIMM board main CPU")?;
    }
    let audio = inventory.audio_layout(layout.audio_prefix)?;
    let mut members = Vec::new();
    program.append_members(&mut members)?;

    for (lane, member_name) in layout.graphics_members.iter().enumerate() {
        let member = inventory.required_member(member_name, "SIMM graphics")?;
        require_member_bytes(&member, 0x20_0000, "SIMM graphics")?;
        members.push(single_load(
            &member,
            Cps2Region::Graphics,
            lane as u64,
            crate::Cps2LoadTransform::InterleaveByte { stride_bytes: 8 },
        ));
    }

    audio.append_members(&mut members)?;
    let mut qsound_bytes = 0_u64;
    for (lane, member_name) in layout.qsound_members.iter().enumerate() {
        let member = inventory.required_member(member_name, "SIMM QSound sample")?;
        require_member_bytes(&member, 0x20_0000, "SIMM QSound sample")?;
        let (destination, transform) = match layout.qsound_load {
            SimmQSoundLoad::ByteInterleaved => (
                lane as u64,
                crate::Cps2LoadTransform::InterleaveByte { stride_bytes: 2 },
            ),
            SimmQSoundLoad::WordSwappedSequential => {
                (qsound_bytes, crate::Cps2LoadTransform::WordSwap16)
            }
        };
        members.push(single_load(
            &member,
            Cps2Region::QSoundSamples,
            destination,
            transform,
        ));
        qsound_bytes = qsound_bytes.checked_add(member.bytes).ok_or_else(|| {
            Cps2LocalArchiveProfileError::InvalidLayout(
                "SIMM QSound region length overflows u64".to_owned(),
            )
        })?;
    }
    let qsound_bytes = usize::try_from(qsound_bytes).map_err(|_| {
        Cps2LocalArchiveProfileError::InvalidLayout("SIMM QSound region is too large".to_owned())
    })?;

    let required_regions = Cps2RequiredRegions::new(
        program.required_region()?,
        Cps2RequiredRegion::complete(0x100_0000),
        audio.required_region()?,
        Cps2RequiredRegion::complete(qsound_bytes),
    );
    local_archive_manifest(
        media,
        layout.input_layout,
        required_regions,
        members,
        layout.board_revision,
    )
}

#[derive(Clone, Debug)]
struct ArchiveMember {
    path: String,
    basename: String,
    stem: String,
    extension: String,
    bytes: u64,
}

impl ArchiveMember {
    fn is_top_level(&self) -> bool {
        !self.path.contains('/') && !self.path.contains('\\')
    }
}

#[derive(Debug)]
struct ArchiveInventory {
    /// A basename is omitted when a merged archive supplies only conflicting nested variants.
    /// Top-level parent members always win over nested clone-only variants.
    members: BTreeMap<String, Option<ArchiveMember>>,
}

impl ArchiveInventory {
    fn from_media(media: &Cps2Media) -> Result<Self, Cps2LocalArchiveProfileError> {
        let cursor = Cursor::new(media.archive_snapshot());
        let mut archive = ZipArchive::new(cursor)
            .map_err(|error| Cps2LocalArchiveProfileError::ArchiveMetadata(error.to_string()))?;
        let mut members = BTreeMap::<String, Option<ArchiveMember>>::new();
        for index in 0..archive.len() {
            let entry = archive.by_index(index).map_err(|error| {
                Cps2LocalArchiveProfileError::ArchiveMetadata(format!(
                    "failed to inspect ZIP entry {index}: {error}"
                ))
            })?;
            if entry.is_dir() {
                continue;
            }
            let path = entry.name().to_owned();
            let basename = path
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            let Some((stem, extension)) = basename.rsplit_once('.') else {
                continue;
            };
            let member = ArchiveMember {
                path,
                basename: basename.clone(),
                stem: stem.to_owned(),
                extension: extension.to_owned(),
                bytes: entry.size(),
            };
            let preferred = match members.remove(&basename) {
                None => Some(member),
                Some(Some(existing)) if existing.is_top_level() && !member.is_top_level() => {
                    Some(existing)
                }
                Some(Some(existing)) if !existing.is_top_level() && member.is_top_level() => {
                    Some(member)
                }
                Some(Some(_)) => None,
                Some(None) if member.is_top_level() => Some(member),
                Some(None) => None,
            };
            members.insert(basename, preferred);
        }
        Ok(Self { members })
    }

    fn preferred_members(&self) -> impl Iterator<Item = &ArchiveMember> {
        self.members.values().filter_map(Option::as_ref)
    }

    fn preferred_member(&self, basename: &str) -> Option<ArchiveMember> {
        self.members
            .get(basename)
            .and_then(|member| member.as_ref().cloned())
    }

    fn required_member(
        &self,
        basename: &str,
        role: &'static str,
    ) -> Result<ArchiveMember, Cps2LocalArchiveProfileError> {
        self.preferred_member(basename).ok_or_else(|| {
            Cps2LocalArchiveProfileError::MissingRequiredMember {
                role,
                expected: basename.to_owned(),
            }
        })
    }

    fn select_program(
        &self,
        selected_set_id: &str,
    ) -> Result<ProgramLayout, Cps2LocalArchiveProfileError> {
        let (prefix, shared_prefix) = if let Some(prefix) = parent_program_prefix(selected_set_id) {
            (
                prefix.to_owned(),
                strip_program_variant_suffix(prefix).to_owned(),
            )
        } else {
            self.infer_program_prefix(selected_set_id)?
        };
        let mut slots = BTreeSet::new();
        for member in self.preferred_members() {
            if (member.stem == prefix || member.stem == shared_prefix)
                && let Some(slot) = program_slot(&member.extension)
            {
                slots.insert(slot);
            }
        }
        let last_slot = slots.iter().next_back().copied().ok_or_else(|| {
            Cps2LocalArchiveProfileError::NoProgramCandidate {
                selected_set_id: selected_set_id.to_owned(),
            }
        })?;
        if last_slot < 4 {
            return Err(Cps2LocalArchiveProfileError::InvalidLayout(format!(
                "program prefix {prefix} does not contain both .03 and .04"
            )));
        }
        let mut members = Vec::new();
        for slot in 3..=last_slot {
            members.push(self.select_program_slot(&prefix, &shared_prefix, slot)?);
        }
        Ok(ProgramLayout {
            shared_prefix,
            members,
        })
    }

    fn infer_program_prefix(
        &self,
        selected_set_id: &str,
    ) -> Result<(String, String), Cps2LocalArchiveProfileError> {
        let mut world_prefixes = BTreeSet::new();
        let mut fallback_prefixes = BTreeSet::new();
        for member in self.preferred_members() {
            if member.stem.contains("simm") || program_slot(&member.extension) != Some(3) {
                continue;
            }
            fallback_prefixes.insert(member.stem.clone());
            if member.stem.ends_with('e') {
                world_prefixes.insert(member.stem.clone());
            }
        }
        let (prefixes, has_world_program) = if world_prefixes.is_empty() {
            (fallback_prefixes, false)
        } else {
            (world_prefixes, true)
        };
        if prefixes.is_empty() {
            return Err(Cps2LocalArchiveProfileError::NoProgramCandidate {
                selected_set_id: selected_set_id.to_owned(),
            });
        }
        if prefixes.len() != 1 {
            return Err(Cps2LocalArchiveProfileError::AmbiguousProgramCandidate {
                selected_set_id: selected_set_id.to_owned(),
                candidates: prefixes.into_iter().collect(),
            });
        }
        let prefix = prefixes.into_iter().next().expect("non-empty prefix set");
        let shared_prefix = if has_world_program {
            strip_program_variant_suffix(&prefix).to_owned()
        } else {
            prefix.clone()
        };
        Ok((prefix, shared_prefix))
    }

    fn select_program_slot(
        &self,
        prefix: &str,
        shared_prefix: &str,
        slot: u8,
    ) -> Result<ArchiveMember, Cps2LocalArchiveProfileError> {
        let mut exact = self
            .preferred_members()
            .filter(|member| member.stem == prefix && program_slot(&member.extension) == Some(slot))
            .cloned()
            .collect::<Vec<_>>();
        if exact.is_empty() && prefix != shared_prefix {
            exact = self
                .preferred_members()
                .filter(|member| {
                    member.stem == shared_prefix && program_slot(&member.extension) == Some(slot)
                })
                .cloned()
                .collect();
        }
        choose_highest_revision(exact, "main CPU program")
    }

    fn graphics_layout(
        &self,
        prefix: &str,
        selected_set_id: &str,
    ) -> Result<GraphicsLayout, Cps2LocalArchiveProfileError> {
        if let Some(rules) = explicit_graphics_bank_rules(selected_set_id) {
            let placements = rules
                .iter()
                .copied()
                .map(|rule| {
                    self.required_graphics_bank(prefix, rule.lanes).map(|bank| {
                        GraphicsBankPlacement {
                            bank,
                            base: rule.base,
                        }
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            return GraphicsLayout::new(placements);
        }

        let first = self.graphics_bank(prefix, [13, 15, 17, 19])?;
        let second = self.graphics_bank(prefix, [14, 16, 18, 20])?;
        match (first, second) {
            (Some(first), Some(second)) => {
                let second_base = first.span()?;
                GraphicsLayout::new(vec![
                    GraphicsBankPlacement {
                        bank: first,
                        base: 0,
                    },
                    GraphicsBankPlacement {
                        bank: second,
                        base: second_base,
                    },
                ])
            }
            _ => Err(Cps2LocalArchiveProfileError::InvalidLayout(format!(
                "graphics prefix {prefix} must contain both standard four-lane banks; single-bank layouts require an explicit profile"
            ))),
        }
    }

    fn required_graphics_bank(
        &self,
        prefix: &str,
        lanes: [u8; 4],
    ) -> Result<GraphicsBank, Cps2LocalArchiveProfileError> {
        self.graphics_bank(prefix, lanes)?.ok_or_else(|| {
            Cps2LocalArchiveProfileError::MissingRequiredMember {
                role: "graphics bank lane",
                expected: format!("{prefix}.{}m", lanes[0]),
            }
        })
    }

    fn graphics_bank(
        &self,
        prefix: &str,
        lanes: [u8; 4],
    ) -> Result<Option<GraphicsBank>, Cps2LocalArchiveProfileError> {
        let names = lanes.map(|lane| format!("{prefix}.{lane}m"));
        let found = names.clone().map(|name| self.preferred_member(&name));
        if found.iter().all(Option::is_none) {
            return Ok(None);
        }
        let mut members = Vec::with_capacity(found.len());
        for (name, member) in names.iter().zip(found) {
            members.push(member.ok_or_else(|| {
                Cps2LocalArchiveProfileError::MissingRequiredMember {
                    role: "graphics bank lane",
                    expected: name.clone(),
                }
            })?);
        }
        let bytes = members[0].bytes;
        if bytes == 0
            || !bytes.is_multiple_of(2)
            || members.iter().any(|member| member.bytes != bytes)
        {
            return Err(Cps2LocalArchiveProfileError::InvalidLayout(format!(
                "graphics bank {} has inconsistent or odd lane lengths",
                names.join(", ")
            )));
        }
        Ok(Some(GraphicsBank { members, bytes }))
    }

    fn audio_layout(&self, prefix: &str) -> Result<AudioLayout, Cps2LocalArchiveProfileError> {
        let first = self.required_numbered_member(prefix, 1, "Z80 audio")?;
        if first.bytes != 0x20_000 {
            return Err(Cps2LocalArchiveProfileError::InvalidLayout(format!(
                "Z80 audio member {} must use the standard 0x20000-byte layout",
                first.path
            )));
        }
        let second = self.optional_numbered_member(prefix, 2)?;
        if second
            .as_ref()
            .is_some_and(|member| member.bytes != 0x20_000)
        {
            return Err(Cps2LocalArchiveProfileError::InvalidLayout(format!(
                "second Z80 audio member {prefix}.02 must use the standard 0x20000-byte layout"
            )));
        }
        Ok(AudioLayout { first, second })
    }

    fn qsound_samples(
        &self,
        prefix: &str,
        selected_set_id: &str,
    ) -> Result<SampleLayout, Cps2LocalArchiveProfileError> {
        let first = self.required_exact_member(prefix, "11m", "QSound sample")?;
        let second = self.optional_exact_member(prefix, "12m");
        if second.is_none() && !has_explicit_single_qsound_sample(selected_set_id) {
            return Err(Cps2LocalArchiveProfileError::MissingRequiredMember {
                role: "QSound sample",
                expected: format!("{prefix}.12m"),
            });
        }
        for member in std::iter::once(&first).chain(second.as_ref()) {
            if member.bytes == 0 || !member.bytes.is_multiple_of(2) {
                return Err(Cps2LocalArchiveProfileError::InvalidLayout(format!(
                    "QSound sample member {} has an invalid byte length",
                    member.path
                )));
            }
        }
        Ok(SampleLayout { first, second })
    }

    fn required_numbered_member(
        &self,
        prefix: &str,
        slot: u8,
        role: &'static str,
    ) -> Result<ArchiveMember, Cps2LocalArchiveProfileError> {
        self.optional_numbered_member(prefix, slot)?.ok_or_else(|| {
            Cps2LocalArchiveProfileError::MissingRequiredMember {
                role,
                expected: format!("{prefix}.{slot:02}"),
            }
        })
    }

    fn optional_numbered_member(
        &self,
        prefix: &str,
        slot: u8,
    ) -> Result<Option<ArchiveMember>, Cps2LocalArchiveProfileError> {
        let candidates = self
            .preferred_members()
            .filter(|member| {
                member.stem == prefix && numbered_slot(&member.extension) == Some(slot)
            })
            .cloned()
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Ok(None);
        }
        choose_highest_revision(candidates, "numbered ROM").map(Some)
    }

    fn required_exact_member(
        &self,
        prefix: &str,
        extension: &str,
        role: &'static str,
    ) -> Result<ArchiveMember, Cps2LocalArchiveProfileError> {
        self.required_member(&format!("{prefix}.{extension}"), role)
    }

    fn optional_exact_member(&self, prefix: &str, extension: &str) -> Option<ArchiveMember> {
        self.preferred_member(&format!("{prefix}.{extension}"))
    }
}

#[derive(Debug)]
struct ProgramLayout {
    shared_prefix: String,
    members: Vec<ArchiveMember>,
}

impl ProgramLayout {
    fn common_prefix(&self) -> &str {
        &self.shared_prefix
    }

    fn total_bytes(&self) -> Result<usize, Cps2LocalArchiveProfileError> {
        self.members.iter().try_fold(0_usize, |total, member| {
            let bytes = usize::try_from(member.bytes).map_err(|_| {
                Cps2LocalArchiveProfileError::InvalidLayout(format!(
                    "main CPU member {} is too large",
                    member.path
                ))
            })?;
            if bytes == 0 || !bytes.is_multiple_of(2) {
                return Err(Cps2LocalArchiveProfileError::InvalidLayout(format!(
                    "main CPU member {} has an invalid byte length",
                    member.path
                )));
            }
            total.checked_add(bytes).ok_or_else(|| {
                Cps2LocalArchiveProfileError::InvalidLayout(
                    "main CPU region length overflows usize".to_owned(),
                )
            })
        })
    }

    fn required_region(&self) -> Result<Cps2RequiredRegion, Cps2LocalArchiveProfileError> {
        let program_bytes = self.total_bytes()?;
        let program_aperture = next_program_aperture(program_bytes)?;
        if program_aperture == program_bytes {
            Ok(Cps2RequiredRegion::complete(program_aperture))
        } else {
            Ok(Cps2RequiredRegion::exact_ranges(
                program_aperture,
                vec![region_range(0, program_bytes, "main CPU program")?],
            ))
        }
    }

    fn append_members(
        &self,
        destination: &mut Vec<Cps2PhysicalRomMember>,
    ) -> Result<(), Cps2LocalArchiveProfileError> {
        let mut offset = 0_u64;
        for member in &self.members {
            destination.push(single_load(
                member,
                Cps2Region::MainCpu,
                offset,
                crate::Cps2LoadTransform::WordSwap16,
            ));
            offset = offset.checked_add(member.bytes).ok_or_else(|| {
                Cps2LocalArchiveProfileError::InvalidLayout(
                    "main CPU destination range overflows u64".to_owned(),
                )
            })?;
        }
        Ok(())
    }
}

#[derive(Debug)]
struct GraphicsBank {
    members: Vec<ArchiveMember>,
    bytes: u64,
}

#[derive(Debug)]
struct GraphicsBankPlacement {
    bank: GraphicsBank,
    base: usize,
}

#[derive(Debug)]
struct GraphicsLayout {
    placements: Vec<GraphicsBankPlacement>,
    required_region: Cps2RequiredRegion,
}

impl GraphicsLayout {
    fn new(
        mut placements: Vec<GraphicsBankPlacement>,
    ) -> Result<Self, Cps2LocalArchiveProfileError> {
        if placements.is_empty() {
            return Err(Cps2LocalArchiveProfileError::InvalidLayout(
                "graphics layout must declare at least one bank".to_owned(),
            ));
        }
        placements.sort_by_key(|placement| placement.base);

        let mut coverage_segments = Vec::<(usize, usize)>::with_capacity(placements.len());
        for placement in &placements {
            let span = placement.bank.span()?;
            let end = placement.base.checked_add(span).ok_or_else(|| {
                Cps2LocalArchiveProfileError::InvalidLayout(
                    "graphics bank destination range overflows usize".to_owned(),
                )
            })?;
            if let Some((_, previous_end)) = coverage_segments.last_mut() {
                if placement.base < *previous_end {
                    return Err(Cps2LocalArchiveProfileError::InvalidLayout(
                        "graphics bank placements overlap".to_owned(),
                    ));
                }
                if placement.base == *previous_end {
                    *previous_end = end;
                    continue;
                }
            }
            coverage_segments.push((placement.base, end));
        }

        let region_bytes = coverage_segments
            .last()
            .map(|(_, end)| *end)
            .expect("non-empty graphics placements produce a coverage segment");
        let required_region = if matches!(coverage_segments.as_slice(), [(0, end)] if *end == region_bytes)
        {
            Cps2RequiredRegion::complete(region_bytes)
        } else {
            let ranges = coverage_segments
                .into_iter()
                .map(|(start, end)| region_range(start, end - start, "graphics bank"))
                .collect::<Result<Vec<_>, _>>()?;
            Cps2RequiredRegion::exact_ranges(region_bytes, ranges)
        };

        Ok(Self {
            placements,
            required_region,
        })
    }

    fn required_region(&self) -> Cps2RequiredRegion {
        self.required_region.clone()
    }

    fn append_members(
        &self,
        destination: &mut Vec<Cps2PhysicalRomMember>,
    ) -> Result<(), Cps2LocalArchiveProfileError> {
        for placement in &self.placements {
            append_graphics_bank(destination, &placement.bank, placement.base)?;
        }
        Ok(())
    }
}

impl GraphicsBank {
    fn span(&self) -> Result<usize, Cps2LocalArchiveProfileError> {
        usize::try_from(self.bytes)
            .ok()
            .and_then(|bytes| bytes.checked_mul(4))
            .ok_or_else(|| {
                Cps2LocalArchiveProfileError::InvalidLayout(
                    "graphics bank length overflows usize".to_owned(),
                )
            })
    }
}

#[derive(Clone, Copy)]
struct GraphicsBankRule {
    lanes: [u8; 4],
    base: usize,
}

const FIRST_GRAPHICS_BANK_LANES: [u8; 4] = [13, 15, 17, 19];
const SECOND_GRAPHICS_BANK_LANES: [u8; 4] = [14, 16, 18, 20];
const THIRD_GRAPHICS_BANK_LANES: [u8; 4] = [21, 23, 25, 27];

const SINGLE_FIRST_BANK_AT_START: [GraphicsBankRule; 1] = [GraphicsBankRule {
    lanes: FIRST_GRAPHICS_BANK_LANES,
    base: 0,
}];
const SINGLE_SECOND_BANK_AFTER_EMPTY_PREFIX: [GraphicsBankRule; 1] = [GraphicsBankRule {
    lanes: SECOND_GRAPHICS_BANK_LANES,
    base: 0x80_0000,
}];
const RINGDEST_GRAPHICS_BANKS: [GraphicsBankRule; 3] = [
    GraphicsBankRule {
        lanes: FIRST_GRAPHICS_BANK_LANES,
        base: 0,
    },
    GraphicsBankRule {
        lanes: SECOND_GRAPHICS_BANK_LANES,
        base: 0x80_0000,
    },
    GraphicsBankRule {
        lanes: THIRD_GRAPHICS_BANK_LANES,
        base: 0x100_0000,
    },
];
const SSF2T_GRAPHICS_BANKS: [GraphicsBankRule; 3] = [
    GraphicsBankRule {
        lanes: FIRST_GRAPHICS_BANK_LANES,
        base: 0,
    },
    GraphicsBankRule {
        lanes: SECOND_GRAPHICS_BANK_LANES,
        base: 0x80_0000,
    },
    GraphicsBankRule {
        lanes: THIRD_GRAPHICS_BANK_LANES,
        base: 0xc0_0000,
    },
];

/// Nonstandard bank positions are compiled layout facts, never inferred from a missing member.
fn explicit_graphics_bank_rules(selected_set_id: &str) -> Option<&'static [GraphicsBankRule]> {
    match selected_set_id {
        "batcir" | "dimahoo" | "gigawing" | "hsf2" => Some(&SINGLE_FIRST_BANK_AT_START),
        "megaman2" | "sfa" => Some(&SINGLE_SECOND_BANK_AFTER_EMPTY_PREFIX),
        "ringdest" => Some(&RINGDEST_GRAPHICS_BANKS),
        "ssf2t" => Some(&SSF2T_GRAPHICS_BANKS),
        _ => None,
    }
}

#[derive(Debug)]
struct AudioLayout {
    first: ArchiveMember,
    second: Option<ArchiveMember>,
}

impl AudioLayout {
    fn required_region(&self) -> Result<Cps2RequiredRegion, Cps2LocalArchiveProfileError> {
        let tail = usize::try_from(self.first.bytes - 0x8_000).map_err(|_| {
            Cps2LocalArchiveProfileError::InvalidLayout("Z80 audio tail is too large".to_owned())
        })?;
        let second_bytes = self
            .second
            .as_ref()
            .map(|member| usize::try_from(member.bytes))
            .transpose()
            .map_err(|_| {
                Cps2LocalArchiveProfileError::InvalidLayout(
                    "second Z80 audio member is too large".to_owned(),
                )
            })?
            .unwrap_or_default();
        let bank_start = 0x10_000_usize;
        let bank_bytes = tail.checked_add(second_bytes).ok_or_else(|| {
            Cps2LocalArchiveProfileError::InvalidLayout("Z80 audio bank range overflows".to_owned())
        })?;
        let total = bank_start.checked_add(bank_bytes).ok_or_else(|| {
            Cps2LocalArchiveProfileError::InvalidLayout(
                "Z80 audio region range overflows".to_owned(),
            )
        })?;
        Ok(Cps2RequiredRegion::exact_ranges(
            total,
            vec![
                region_range(0, 0x8_000, "Z80 fixed window")?,
                region_range(bank_start, bank_bytes, "Z80 bank window")?,
            ],
        ))
    }

    fn append_members(
        &self,
        destination: &mut Vec<Cps2PhysicalRomMember>,
    ) -> Result<(), Cps2LocalArchiveProfileError> {
        let tail = self.first.bytes - 0x8_000;
        destination.push(Cps2PhysicalRomMember::new(
            self.first.path.clone(),
            self.first.bytes,
            vec![
                Cps2PhysicalRomLoad::new(
                    0,
                    0x8_000,
                    Cps2Region::AudioCpu,
                    0,
                    crate::Cps2LoadTransform::Direct,
                ),
                Cps2PhysicalRomLoad::new(
                    0x8_000,
                    tail,
                    Cps2Region::AudioCpu,
                    0x10_000,
                    crate::Cps2LoadTransform::Direct,
                ),
            ],
        ));
        if let Some(second) = &self.second {
            let destination_offset = 0x10_000_u64.checked_add(tail).ok_or_else(|| {
                Cps2LocalArchiveProfileError::InvalidLayout(
                    "second Z80 audio destination overflows".to_owned(),
                )
            })?;
            destination.push(single_load(
                second,
                Cps2Region::AudioCpu,
                destination_offset,
                crate::Cps2LoadTransform::Direct,
            ));
        }
        Ok(())
    }
}

#[derive(Debug)]
struct SampleLayout {
    first: ArchiveMember,
    second: Option<ArchiveMember>,
}

impl SampleLayout {
    fn total_bytes(&self) -> Result<usize, Cps2LocalArchiveProfileError> {
        let first = usize::try_from(self.first.bytes).map_err(|_| {
            Cps2LocalArchiveProfileError::InvalidLayout(
                "first QSound sample member is too large".to_owned(),
            )
        })?;
        let second = self
            .second
            .as_ref()
            .map(|member| usize::try_from(member.bytes))
            .transpose()
            .map_err(|_| {
                Cps2LocalArchiveProfileError::InvalidLayout(
                    "second QSound sample member is too large".to_owned(),
                )
            })?
            .unwrap_or_default();
        first.checked_add(second).ok_or_else(|| {
            Cps2LocalArchiveProfileError::InvalidLayout(
                "QSound sample region length overflows usize".to_owned(),
            )
        })
    }

    fn append_members(
        &self,
        destination: &mut Vec<Cps2PhysicalRomMember>,
    ) -> Result<(), Cps2LocalArchiveProfileError> {
        destination.push(single_load(
            &self.first,
            Cps2Region::QSoundSamples,
            0,
            crate::Cps2LoadTransform::WordSwap16,
        ));
        if let Some(second) = &self.second {
            destination.push(single_load(
                second,
                Cps2Region::QSoundSamples,
                self.first.bytes,
                crate::Cps2LoadTransform::WordSwap16,
            ));
        }
        Ok(())
    }
}

/// A single 0x800000-byte sample ROM is source-defined for this parent set.
fn has_explicit_single_qsound_sample(selected_set_id: &str) -> bool {
    matches!(selected_set_id, "hsf2")
}

fn append_graphics_bank(
    destination: &mut Vec<Cps2PhysicalRomMember>,
    bank: &GraphicsBank,
    base: usize,
) -> Result<(), Cps2LocalArchiveProfileError> {
    for (lane, member) in bank.members.iter().enumerate() {
        let destination_offset = base
            .checked_add(lane * 2)
            .and_then(|offset| u64::try_from(offset).ok())
            .ok_or_else(|| {
                Cps2LocalArchiveProfileError::InvalidLayout(
                    "graphics destination offset overflows u64".to_owned(),
                )
            })?;
        destination.push(single_load(
            member,
            Cps2Region::Graphics,
            destination_offset,
            crate::Cps2LoadTransform::InterleaveWord16 { stride_bytes: 8 },
        ));
    }
    Ok(())
}

fn single_load(
    member: &ArchiveMember,
    region: Cps2Region,
    destination_offset: u64,
    transform: crate::Cps2LoadTransform,
) -> Cps2PhysicalRomMember {
    Cps2PhysicalRomMember::new(
        member.path.clone(),
        member.bytes,
        vec![Cps2PhysicalRomLoad::new(
            0,
            member.bytes,
            region,
            destination_offset,
            transform,
        )],
    )
}

fn require_member_bytes(
    member: &ArchiveMember,
    expected_bytes: u64,
    role: &'static str,
) -> Result<(), Cps2LocalArchiveProfileError> {
    if member.bytes == expected_bytes {
        return Ok(());
    }
    Err(Cps2LocalArchiveProfileError::InvalidLayout(format!(
        "{role} member {} is {} bytes; expected {expected_bytes:#x}",
        member.path, member.bytes
    )))
}

fn choose_highest_revision(
    mut candidates: Vec<ArchiveMember>,
    role: &'static str,
) -> Result<ArchiveMember, Cps2LocalArchiveProfileError> {
    candidates.sort_by(|left, right| {
        revision_suffix(&left.extension)
            .cmp(revision_suffix(&right.extension))
            .then_with(|| left.basename.cmp(&right.basename))
    });
    candidates.pop().ok_or_else(|| {
        Cps2LocalArchiveProfileError::InvalidLayout(format!("missing {role} candidate"))
    })
}

fn revision_suffix(extension: &str) -> &str {
    extension.get(2..).unwrap_or_default()
}

fn numbered_slot(extension: &str) -> Option<u8> {
    let digits = extension.get(..2)?;
    let slot = digits.parse::<u8>().ok()?;
    extension[2..]
        .chars()
        .all(|character| character.is_ascii_alphanumeric())
        .then_some(slot)
}

fn program_slot(extension: &str) -> Option<u8> {
    let slot = numbered_slot(extension)?;
    (3..=10).contains(&slot).then_some(slot)
}

fn next_program_aperture(program_bytes: usize) -> Result<usize, Cps2LocalArchiveProfileError> {
    let aperture = program_bytes.checked_next_power_of_two().ok_or_else(|| {
        Cps2LocalArchiveProfileError::InvalidLayout(
            "main CPU program aperture overflows".to_owned(),
        )
    })?;
    if aperture > crate::CPS2_MAX_MAIN_CPU_BYTES {
        return Err(Cps2LocalArchiveProfileError::InvalidLayout(format!(
            "main CPU program aperture {aperture:#x} exceeds CPS-2 maximum"
        )));
    }
    Ok(aperture)
}

/// Parent sets whose canonical program region uses a non-`e` revision suffix.
///
/// These are source-derived physical layout facts. Keeping them compiled avoids
/// guessing among clone programs stored in a MAME-compatible merged archive.
fn parent_program_prefix(selected_set_id: &str) -> Option<&'static str> {
    match selected_set_id {
        "choko" => Some("tkoj"),
        "gigawing" => Some("ggwu"),
        "hsf2" => Some("hs2u"),
        "jyangoku" => Some("majj"),
        "mmancp2u" => Some("rcmu"),
        "megaman2" => Some("rm2u"),
        "mmatrix" => Some("mmxu"),
        "sfz2al" => Some("szaa"),
        "sgemf" => Some("pcfu"),
        "vhunt2" => Some("vh2j"),
        "vsav2" => Some("vs2j"),
        _ => None,
    }
}

fn strip_program_variant_suffix(prefix: &str) -> &str {
    let Some(last) = prefix.chars().last() else {
        return prefix;
    };
    if !last.is_ascii_alphabetic() {
        return prefix;
    }
    let without_suffix = &prefix[..prefix.len() - last.len_utf8()];
    if without_suffix.is_empty() {
        prefix
    } else {
        without_suffix
    }
}

fn region_range(
    start: usize,
    bytes: usize,
    role: &'static str,
) -> Result<Cps2RegionRange, Cps2LocalArchiveProfileError> {
    Cps2RegionRange::new(start, bytes).map_err(|error| {
        Cps2LocalArchiveProfileError::InvalidLayout(format!("invalid {role} range: {error}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cps2ContentManifest, Cps2RegionSizes};
    use sha2::{Digest, Sha256};
    use std::io::{Cursor, Write};
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions as FileOptions;

    #[test]
    fn common_archive_layout_binds_without_reopening_the_media_path() {
        let bytes = common_archive();
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        let content = Cps2ContentManifest::new("local", bytes.len() as u64, digest).unwrap();
        let media = Cps2Media::parse_candidate_from_reader(Cursor::new(bytes), &content).unwrap();

        let manifest = local_archive_research_board_manifest(&media).unwrap();
        let bound = manifest.bind_media(&media).unwrap();

        assert_eq!(manifest.selected_set_id(), "local");
        assert_eq!(
            manifest.input_layout(),
            Cps2InputLayout::TwoPlayerSixButtons
        );
        assert_eq!(
            bound.region_sizes(),
            Cps2RegionSizes {
                main_cpu: 0x20_0000,
                graphics: 0x20,
                audio_cpu: 0x48_000,
                qsound_samples: 0x40,
            }
        );
    }

    #[test]
    fn merged_archive_without_a_unique_world_program_is_rejected() {
        let bytes = archive_bytes([
            ("local.key", vec![0; 20]),
            ("onee.03", vec![0; 0x80000]),
            ("twoe.03", vec![0; 0x80000]),
        ]);
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        let content = Cps2ContentManifest::new("local", bytes.len() as u64, digest).unwrap();
        let media = Cps2Media::parse_candidate_from_reader(Cursor::new(bytes), &content).unwrap();

        assert!(matches!(
            local_archive_research_board_manifest(&media),
            Err(Cps2LocalArchiveProfileError::AmbiguousProgramCandidate { .. })
        ));
    }

    #[test]
    fn top_level_parent_members_win_over_nested_clone_duplicates() {
        let mut entries = common_archive_entries();
        entries.push(("clone-one/loc.13m", vec![0x11; 4]));
        entries.push(("clone-two/LOC.13M", vec![0x22; 4]));
        let bytes = archive_bytes(entries);
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        let content = Cps2ContentManifest::new("local", bytes.len() as u64, digest).unwrap();
        let media = Cps2Media::parse_candidate_from_reader(Cursor::new(bytes), &content).unwrap();

        let manifest = local_archive_research_board_manifest(&media).unwrap();
        assert!(manifest.bind_media(&media).is_ok());
    }

    #[test]
    fn duplicate_top_level_payloads_are_rejected_before_layout_selection() {
        let mut bytes = archive_bytes(common_archive_entries());
        let source = b"loc.15m";
        let duplicate = b"loc.13m";
        let mut replacements = 0;
        for offset in 0..=bytes.len() - source.len() {
            if &bytes[offset..offset + source.len()] == source {
                bytes[offset..offset + source.len()].copy_from_slice(duplicate);
                replacements += 1;
            }
        }
        assert_eq!(
            replacements, 2,
            "the test ZIP must contain the local and central-directory member names"
        );
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        let content = Cps2ContentManifest::new("local", bytes.len() as u64, digest).unwrap();
        let error = Cps2Media::parse_candidate_from_reader(Cursor::new(bytes), &content)
            .expect_err("duplicate archive member must be rejected before layout selection");

        assert!(matches!(
            error,
            crate::Cps2MediaError::ZipAdmissionRejected { reason }
                if reason.starts_with("parser reported ")
                    && reason.contains(" after preflight admitted ")
        ));
    }

    #[test]
    fn source_defined_parent_program_prefix_disambiguates_merged_clone_programs() {
        let bytes = archive_bytes(mmatrix_archive_entries());
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        let content = Cps2ContentManifest::new("mmatrix", bytes.len() as u64, digest).unwrap();
        let media = Cps2Media::parse_candidate_from_reader(Cursor::new(bytes), &content).unwrap();

        let manifest = local_archive_research_board_manifest(&media).unwrap();
        assert_eq!(manifest.selected_set_id(), "mmatrix");
        assert!(matches!(
            manifest.bind_media(&media),
            Err(crate::Cps2ResearchManifestError::MediaBinding(reason))
                if reason.contains("is 4 bytes; expected 4194304")
        ));
    }

    fn common_archive() -> Vec<u8> {
        archive_bytes(common_archive_entries())
    }

    fn common_archive_entries() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("local.key", vec![0; 20]),
            ("loce.03a", vec![0; 0x80000]),
            ("loce.04a", vec![0; 0x80000]),
            ("loc.05a", vec![0; 0x80000]),
            ("loc.06a", vec![0; 0x80000]),
            ("loc.13m", vec![0; 4]),
            ("loc.15m", vec![0; 4]),
            ("loc.17m", vec![0; 4]),
            ("loc.19m", vec![0; 4]),
            ("loc.14m", vec![0; 4]),
            ("loc.16m", vec![0; 4]),
            ("loc.18m", vec![0; 4]),
            ("loc.20m", vec![0; 4]),
            ("loc.01", vec![0; 0x20000]),
            ("loc.02", vec![0; 0x20000]),
            ("loc.11m", vec![0; 0x20]),
            ("loc.12m", vec![0; 0x20]),
        ]
    }

    fn mmatrix_archive_entries() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("mmatrix.key", vec![0; 20]),
            ("mmxu.03", vec![0; 0x80000]),
            ("mmxu.04", vec![0; 0x80000]),
            ("mmxu.05", vec![0; 0x80000]),
            ("mmx.06", vec![0; 0x80000]),
            ("mmxa.03", vec![0; 0x80000]),
            ("mmxa.04", vec![0; 0x80000]),
            ("mmxa.05", vec![0; 0x80000]),
            ("mmx.13m", vec![0; 4]),
            ("mmx.15m", vec![0; 4]),
            ("mmx.17m", vec![0; 4]),
            ("mmx.19m", vec![0; 4]),
            ("mmx.14m", vec![0; 4]),
            ("mmx.16m", vec![0; 4]),
            ("mmx.18m", vec![0; 4]),
            ("mmx.20m", vec![0; 4]),
            ("mmx.01", vec![0; 0x20000]),
            ("mmx.11m", vec![0; 0x20]),
            ("mmx.12m", vec![0; 0x20]),
        ]
    }

    fn archive_bytes(entries: impl IntoIterator<Item = (&'static str, Vec<u8>)>) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut archive = ZipWriter::new(Cursor::new(&mut bytes));
            for (name, payload) in entries {
                archive.start_file(name, FileOptions::default()).unwrap();
                archive.write_all(&payload).unwrap();
            }
            archive.finish().unwrap();
        }
        bytes
    }
}
