//! Source-owned fixed CPS-3 no-CD profile declarations.
//!
//! Each profile binds one exact archive layout and its reviewed original-CPS-3 security family.
//! The profiles are research-only: they do not provide CHD installation, SCSI, rendering, audio,
//! input routing, persistence, or a product launch surface.

use crate::Cps3SecurityProfile;
use crate::no_cd_research::{
    Cps3NoCdProfileDefinition, Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError,
    Cps3NoCdSimmMember, build_no_cd_research_board_manifest, security_profile_for_definition,
};

pub(crate) const CPS3_SFIIIN_RESEARCH_MANIFEST_ID: &str = "sfiiin.cps3.research";
pub(crate) const CPS3_SFIIIN_RESEARCH_MANIFEST_REVISION: u32 = 1;
pub(crate) const CPS3_SFIIIN_RESEARCH_SET_ID: &str = "sfiiin";
pub(crate) const CPS3_SFIIIN_RESEARCH_ARCHIVE_ID: &str = "sfiii";
pub(crate) const CPS3_SFIIIN_RESEARCH_ARCHIVE_FILE_NAME: &str = "sfiii.zip";
pub(crate) const CPS3_SFIIIN_BOOT_FLASH_MEMBER_PATH: &str = "sfiiin/sfiii_asia_nocd.29f400.u2";

const SFIIIN_SIMM_MEMBERS: [Cps3NoCdSimmMember; 22] = [
    Cps3NoCdSimmMember::new(
        1,
        0,
        "sfiii-simm1.0",
        "5d9061f76680642e730373e3ac29b24926dc5c0c",
    ),
    Cps3NoCdSimmMember::new(
        1,
        1,
        "sfiii-simm1.1",
        "c8452e7e101b8888fb806d1c9874c6be49fc7dbd",
    ),
    Cps3NoCdSimmMember::new(
        1,
        2,
        "sfiii-simm1.2",
        "ade7b28acd11023696c4b20136f3d2f34da6b1be",
    ),
    Cps3NoCdSimmMember::new(
        1,
        3,
        "sfiii-simm1.3",
        "f91c55c4e4fc428ce15d27be38aeed3a483d028c",
    ),
    Cps3NoCdSimmMember::new(
        3,
        0,
        "sfiii-simm3.0",
        "f51bc5de95ab22b87ba09ea721285b308afd0bda",
    ),
    Cps3NoCdSimmMember::new(
        3,
        1,
        "sfiii-simm3.1",
        "e969ce388f6e565d9612e65b0895560c7bb472e6",
    ),
    Cps3NoCdSimmMember::new(
        3,
        2,
        "sfiii-simm3.2",
        "58a9691696c3f26a1150a451567c501f55cf1874",
    ),
    Cps3NoCdSimmMember::new(
        3,
        3,
        "sfiii-simm3.3",
        "2f41d84a96cb5e0d169200a4e9358ad5f407a2b7",
    ),
    Cps3NoCdSimmMember::new(
        3,
        4,
        "sfiii-simm3.4",
        "bcf1023287457d97f09d9f6e9c93fdf24cc24a07",
    ),
    Cps3NoCdSimmMember::new(
        3,
        5,
        "sfiii-simm3.5",
        "2509e5737059251888e4e1efbcdfac86a89ff1a1",
    ),
    Cps3NoCdSimmMember::new(
        3,
        6,
        "sfiii-simm3.6",
        "b8547edb7085e9149aa59d5226ad2d1976cab2bd",
    ),
    Cps3NoCdSimmMember::new(
        3,
        7,
        "sfiii-simm3.7",
        "f4d2e283cb3a4aad4eae4e13963a74e20be7c181",
    ),
    Cps3NoCdSimmMember::new(
        4,
        0,
        "sfiii-simm4.0",
        "2e5024b35b147513ee42eda8748df9d669410377",
    ),
    Cps3NoCdSimmMember::new(
        4,
        1,
        "sfiii-simm4.1",
        "5a185cb76b5999bd826bc9b5ea584a5c3498f69d",
    ),
    Cps3NoCdSimmMember::new(
        4,
        2,
        "sfiii-simm4.2",
        "04a419a3092c98fc4a7693e6acf30ae5a849e5c1",
    ),
    Cps3NoCdSimmMember::new(
        4,
        3,
        "sfiii-simm4.3",
        "33499d6f02bc84c80acb56be078aaed7f8d1300d",
    ),
    Cps3NoCdSimmMember::new(
        4,
        4,
        "sfiii-simm4.4",
        "40e6e9d43cbbd8496b430931b8ab7db01dc1c6d5",
    ),
    Cps3NoCdSimmMember::new(
        4,
        5,
        "sfiii-simm4.5",
        "a823c689098f37a3054d728bddb0033a4b8396f1",
    ),
    Cps3NoCdSimmMember::new(
        4,
        6,
        "sfiii-simm4.6",
        "264cb10fe9b3ede384c7db42bfc58ed5c21ea8f8",
    ),
    Cps3NoCdSimmMember::new(
        4,
        7,
        "sfiii-simm4.7",
        "9c404312a6aabe8e91e68dde193e3972bc1636cd",
    ),
    Cps3NoCdSimmMember::new(
        5,
        0,
        "sfiii-simm5.0",
        "894dadab7957044bf877029c7f8e556d5d6e85d3",
    ),
    Cps3NoCdSimmMember::new(
        5,
        1,
        "sfiii-simm5.1",
        "00de492dd1ef7aef05027a8c501c296b6602e917",
    ),
];
const SFIIIN_DEFINITION: Cps3NoCdProfileDefinition = Cps3NoCdProfileDefinition {
    manifest_id: CPS3_SFIIIN_RESEARCH_MANIFEST_ID,
    manifest_revision: CPS3_SFIIIN_RESEARCH_MANIFEST_REVISION,
    selected_set_id: CPS3_SFIIIN_RESEARCH_SET_ID,
    archive_id: CPS3_SFIIIN_RESEARCH_ARCHIVE_ID,
    archive_file_name: CPS3_SFIIIN_RESEARCH_ARCHIVE_FILE_NAME,
    boot_flash_member_path: CPS3_SFIIIN_BOOT_FLASH_MEMBER_PATH,
    boot_flash_sha1: "86319987f9af4afd272a2488e73de8382743cb37",
    simm_members: &SFIIIN_SIMM_MEMBERS,
};

pub fn sfiiin_research_board_manifest()
-> Result<Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError> {
    build_no_cd_research_board_manifest(&SFIIIN_DEFINITION)
}

pub fn sfiiin_security_profile() -> Result<Cps3SecurityProfile, Cps3NoCdResearchError> {
    security_profile_for_definition(&SFIIIN_DEFINITION)
}

pub(crate) const CPS3_SFIII2N_RESEARCH_MANIFEST_ID: &str = "sfiii2n.cps3.research";
pub(crate) const CPS3_SFIII2N_RESEARCH_MANIFEST_REVISION: u32 = 1;
pub(crate) const CPS3_SFIII2N_RESEARCH_SET_ID: &str = "sfiii2n";
pub(crate) const CPS3_SFIII2N_RESEARCH_ARCHIVE_ID: &str = "sfiii2";
pub(crate) const CPS3_SFIII2N_RESEARCH_ARCHIVE_FILE_NAME: &str = "sfiii2.zip";
pub(crate) const CPS3_SFIII2N_BOOT_FLASH_MEMBER_PATH: &str = "sfiii2_asia_nocd.29f400.u2";

const SFIII2N_SIMM_MEMBERS: [Cps3NoCdSimmMember; 32] = [
    Cps3NoCdSimmMember::new(
        1,
        0,
        "sfiii2-simm1.0",
        "68de034b3a3aeaf4b26122a84ad48b0b763e4122",
    ),
    Cps3NoCdSimmMember::new(
        1,
        1,
        "sfiii2-simm1.1",
        "31fb58fd1360ed8c951e2c4ac898a5a7104528d6",
    ),
    Cps3NoCdSimmMember::new(
        1,
        2,
        "sfiii2-simm1.2",
        "58999f876e64c1a088e8765962a9cd504f22a706",
    ),
    Cps3NoCdSimmMember::new(
        1,
        3,
        "sfiii2-simm1.3",
        "4ccef64f80d2ee63940b0958b500364ee515db51",
    ),
    Cps3NoCdSimmMember::new(
        2,
        0,
        "sfiii2-simm2.0",
        "2c8e26a66d1dcd17c22c70baa2a3ff5a54511514",
    ),
    Cps3NoCdSimmMember::new(
        2,
        1,
        "sfiii2-simm2.1",
        "24df9968a54c330fbe95f8e4dfe6e7dfd144ed0c",
    ),
    Cps3NoCdSimmMember::new(
        2,
        2,
        "sfiii2-simm2.2",
        "9399f64c42f63a64e44a21a2690e44779943a2b2",
    ),
    Cps3NoCdSimmMember::new(
        2,
        3,
        "sfiii2-simm2.3",
        "dc9618a08bb7f44e569ac17605d268511155a14e",
    ),
    Cps3NoCdSimmMember::new(
        3,
        0,
        "sfiii2-simm3.0",
        "d265cc8b1b497eb4bedd63b3f1de60eb1c1db0df",
    ),
    Cps3NoCdSimmMember::new(
        3,
        1,
        "sfiii2-simm3.1",
        "38b224d34c4550f1f33c2c368e2a252d0d176cc0",
    ),
    Cps3NoCdSimmMember::new(
        3,
        2,
        "sfiii2-simm3.2",
        "980ca929114075d1920e2da44f9a22087cc92e55",
    ),
    Cps3NoCdSimmMember::new(
        3,
        3,
        "sfiii2-simm3.3",
        "e604e3832549740f953581fc91e850beda6a73c8",
    ),
    Cps3NoCdSimmMember::new(
        3,
        4,
        "sfiii2-simm3.4",
        "0e76973807039bc66fd0f3233401cea8d2c45f84",
    ),
    Cps3NoCdSimmMember::new(
        3,
        5,
        "sfiii2-simm3.5",
        "f16b2d0792697345145d0e9d950e912a2ffabe0d",
    ),
    Cps3NoCdSimmMember::new(
        3,
        6,
        "sfiii2-simm3.6",
        "5d5067ad36234c5efd57a2baebeffa2f44f2caec",
    ),
    Cps3NoCdSimmMember::new(
        3,
        7,
        "sfiii2-simm3.7",
        "cd4c1812ab422336bfa414e0b2098b472d2f9251",
    ),
    Cps3NoCdSimmMember::new(
        4,
        0,
        "sfiii2-simm4.0",
        "cad3f20ade2e1d3ac52f8c318443da20062ae943",
    ),
    Cps3NoCdSimmMember::new(
        4,
        1,
        "sfiii2-simm4.1",
        "afde2ed4bf3a3e95035fc02c572c5b83178a9467",
    ),
    Cps3NoCdSimmMember::new(
        4,
        2,
        "sfiii2-simm4.2",
        "42d3849f8a9242a89ba465dbc205f310186c67cd",
    ),
    Cps3NoCdSimmMember::new(
        4,
        3,
        "sfiii2-simm4.3",
        "c205101ada86154921e09fed4f6908d15ec60761",
    ),
    Cps3NoCdSimmMember::new(
        4,
        4,
        "sfiii2-simm4.4",
        "24bf9b5f25d7753f1feb09b82611f7482f30d304",
    ),
    Cps3NoCdSimmMember::new(
        4,
        5,
        "sfiii2-simm4.5",
        "6816df2b6c60005fb375530ea93bb30a960c9b01",
    ),
    Cps3NoCdSimmMember::new(
        4,
        6,
        "sfiii2-simm4.6",
        "e8a3b68ebeab193539446c3f6e0a19b37f1f3495",
    ),
    Cps3NoCdSimmMember::new(
        4,
        7,
        "sfiii2-simm4.7",
        "35d9e86637d54405c97fdb7da9c42cc53907cae3",
    ),
    Cps3NoCdSimmMember::new(
        5,
        0,
        "sfiii2-simm5.0",
        "f86e8ebf4b2214be166dbe4ea921058a552364ea",
    ),
    Cps3NoCdSimmMember::new(
        5,
        1,
        "sfiii2-simm5.1",
        "77cdabccf3ecebf142ac86dffe6e24052941e3a1",
    ),
    Cps3NoCdSimmMember::new(
        5,
        2,
        "sfiii2-simm5.2",
        "16f7602a4549a5b724e3fcdb75b0f3c397077b81",
    ),
    Cps3NoCdSimmMember::new(
        5,
        3,
        "sfiii2-simm5.3",
        "a7b631f18ce572a42f46314f37a01d9840abc765",
    ),
    Cps3NoCdSimmMember::new(
        5,
        4,
        "sfiii2-simm5.4",
        "35e9f27fb8b69e3b3a313ea33dc53b1102e5f66e",
    ),
    Cps3NoCdSimmMember::new(
        5,
        5,
        "sfiii2-simm5.5",
        "7bed1b6707974eafbfb62ccb84a51df8a100e070",
    ),
    Cps3NoCdSimmMember::new(
        5,
        6,
        "sfiii2-simm5.6",
        "761ab2c67d0d873ffd74158eb77f7722c076f3e3",
    ),
    Cps3NoCdSimmMember::new(
        5,
        7,
        "sfiii2-simm5.7",
        "33ec2379f30c6fdf47ba72c1d0cad8bdd02f17df",
    ),
];
const SFIII2N_DEFINITION: Cps3NoCdProfileDefinition = Cps3NoCdProfileDefinition {
    manifest_id: CPS3_SFIII2N_RESEARCH_MANIFEST_ID,
    manifest_revision: CPS3_SFIII2N_RESEARCH_MANIFEST_REVISION,
    selected_set_id: CPS3_SFIII2N_RESEARCH_SET_ID,
    archive_id: CPS3_SFIII2N_RESEARCH_ARCHIVE_ID,
    archive_file_name: CPS3_SFIII2N_RESEARCH_ARCHIVE_FILE_NAME,
    boot_flash_member_path: CPS3_SFIII2N_BOOT_FLASH_MEMBER_PATH,
    boot_flash_sha1: "4323deda2789f104b53f32a663196ec16de73215",
    simm_members: &SFIII2N_SIMM_MEMBERS,
};

pub fn sfiii2n_research_board_manifest()
-> Result<Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError> {
    build_no_cd_research_board_manifest(&SFIII2N_DEFINITION)
}

pub fn sfiii2n_security_profile() -> Result<Cps3SecurityProfile, Cps3NoCdResearchError> {
    security_profile_for_definition(&SFIII2N_DEFINITION)
}

pub(crate) const CPS3_JOJON_RESEARCH_MANIFEST_ID: &str = "jojon.cps3.research";
pub(crate) const CPS3_JOJON_RESEARCH_MANIFEST_REVISION: u32 = 1;
pub(crate) const CPS3_JOJON_RESEARCH_SET_ID: &str = "jojon";
pub(crate) const CPS3_JOJON_RESEARCH_ARCHIVE_ID: &str = "jojo";
pub(crate) const CPS3_JOJON_RESEARCH_ARCHIVE_FILE_NAME: &str = "jojo.zip";
pub(crate) const CPS3_JOJON_BOOT_FLASH_MEMBER_PATH: &str = "jojo_asia_nocd.29f400.u2";

const JOJON_SIMM_MEMBERS: [Cps3NoCdSimmMember; 26] = [
    Cps3NoCdSimmMember::new(
        1,
        0,
        "jojon/jojo-simm1.0",
        "4d7e6c1eb7d1bebff2a5069bcd186070a9105474",
    ),
    Cps3NoCdSimmMember::new(
        1,
        1,
        "jojon/jojo-simm1.1",
        "4df70309395f1d2a2e8f85bc34e17453d4a76f81",
    ),
    Cps3NoCdSimmMember::new(
        1,
        2,
        "jojon/jojo-simm1.2",
        "d120b7e2de9502e3261e8dd101f97589b2ed1c38",
    ),
    Cps3NoCdSimmMember::new(
        1,
        3,
        "jojon/jojo-simm1.3",
        "d09409b77460d19b56aaaf4a64356f3d37a1ee41",
    ),
    Cps3NoCdSimmMember::new(
        2,
        0,
        "jojon/jojo-simm2.0",
        "5dc298431644e1ca470aaab752a7d74f2f9dc7a1",
    ),
    Cps3NoCdSimmMember::new(
        2,
        1,
        "jojon/jojo-simm2.1",
        "ebe42a019358461557f69fb17d65d84d0f733415",
    ),
    Cps3NoCdSimmMember::new(
        2,
        2,
        "jojon/jojo-simm2.2",
        "e80271e4013e4391c2cc4229ff1fbd4a2b7c6f04",
    ),
    Cps3NoCdSimmMember::new(
        2,
        3,
        "jojon/jojo-simm2.3",
        "75e9b5da93dd8894cf70fa4dac56f3958be4c766",
    ),
    Cps3NoCdSimmMember::new(
        3,
        0,
        "jojo-simm3.0",
        "662b85a990b04c855773506c936317e62fab4a05",
    ),
    Cps3NoCdSimmMember::new(
        3,
        1,
        "jojo-simm3.1",
        "54ff0e9c164e0d1649522c330ccc7e5d79e0bc85",
    ),
    Cps3NoCdSimmMember::new(
        3,
        2,
        "jojo-simm3.2",
        "9018c8e2b286a333ba606208e90caa764951ea3f",
    ),
    Cps3NoCdSimmMember::new(
        3,
        3,
        "jojo-simm3.3",
        "2552b1730a21ce17d58b69a79ad212a6a5829439",
    ),
    Cps3NoCdSimmMember::new(
        3,
        4,
        "jojo-simm3.4",
        "654563e12d033e8656dc74a268a08b15b171470d",
    ),
    Cps3NoCdSimmMember::new(
        3,
        5,
        "jojo-simm3.5",
        "19ebada8422c7f4bf70d0c9ad42b84268967b316",
    ),
    Cps3NoCdSimmMember::new(
        3,
        6,
        "jojo-simm3.6",
        "7893f5907992e6b903b2683980bba6d3d003bb06",
    ),
    Cps3NoCdSimmMember::new(
        3,
        7,
        "jojo-simm3.7",
        "01741fe1256f4e682f687e94040f4e8bbb8bedb2",
    ),
    Cps3NoCdSimmMember::new(
        4,
        0,
        "jojo-simm4.0",
        "a4d1ddea58a3d42db82a63a5e974cbf38d9b792a",
    ),
    Cps3NoCdSimmMember::new(
        4,
        1,
        "jojo-simm4.1",
        "cb577b89e9e14fda67715716fefd47a782d518ab",
    ),
    Cps3NoCdSimmMember::new(
        4,
        2,
        "jojo-simm4.2",
        "2b406cd1aaa4799a436213dcaa65473eacb4c6d7",
    ),
    Cps3NoCdSimmMember::new(
        4,
        3,
        "jojo-simm4.3",
        "075ee048e17b50188876f25d7a6571d6ace84d7d",
    ),
    Cps3NoCdSimmMember::new(
        4,
        4,
        "jojo-simm4.4",
        "e4946a8029adc5d0bacead8d766521b4ccd1722b",
    ),
    Cps3NoCdSimmMember::new(
        4,
        5,
        "jojo-simm4.5",
        "6457a39f336381b46e587aa2f5f719810ee5bcf9",
    ),
    Cps3NoCdSimmMember::new(
        4,
        6,
        "jojo-simm4.6",
        "e3d77e777c47277d841a9dadc1dd6e3157706a2e",
    ),
    Cps3NoCdSimmMember::new(
        4,
        7,
        "jojo-simm4.7",
        "725adcf71bcee5c8bb839d2d1c5e3456b8c6886b",
    ),
    Cps3NoCdSimmMember::new(
        5,
        0,
        "jojo-simm5.0",
        "29874be9f1da5515c90f5d601aa5924c263f8feb",
    ),
    Cps3NoCdSimmMember::new(
        5,
        1,
        "jojo-simm5.1",
        "16cdfac74d18a6c2216afb1ce6afbd7f15297c32",
    ),
];
const JOJON_DEFINITION: Cps3NoCdProfileDefinition = Cps3NoCdProfileDefinition {
    manifest_id: CPS3_JOJON_RESEARCH_MANIFEST_ID,
    manifest_revision: CPS3_JOJON_RESEARCH_MANIFEST_REVISION,
    selected_set_id: CPS3_JOJON_RESEARCH_SET_ID,
    archive_id: CPS3_JOJON_RESEARCH_ARCHIVE_ID,
    archive_file_name: CPS3_JOJON_RESEARCH_ARCHIVE_FILE_NAME,
    boot_flash_member_path: CPS3_JOJON_BOOT_FLASH_MEMBER_PATH,
    boot_flash_sha1: "c746c7bb5359acc9adced817cb4870b1912eaefd",
    simm_members: &JOJON_SIMM_MEMBERS,
};

pub fn jojon_research_board_manifest()
-> Result<Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError> {
    build_no_cd_research_board_manifest(&JOJON_DEFINITION)
}

pub fn jojon_security_profile() -> Result<Cps3SecurityProfile, Cps3NoCdResearchError> {
    security_profile_for_definition(&JOJON_DEFINITION)
}

pub(crate) const CPS3_JOJOBANR1_RESEARCH_MANIFEST_ID: &str = "jojobanr1.cps3.research";
pub(crate) const CPS3_JOJOBANR1_RESEARCH_MANIFEST_REVISION: u32 = 1;
pub(crate) const CPS3_JOJOBANR1_RESEARCH_SET_ID: &str = "jojobanr1";
pub(crate) const CPS3_JOJOBANR1_RESEARCH_ARCHIVE_ID: &str = "jojoba";
pub(crate) const CPS3_JOJOBANR1_RESEARCH_ARCHIVE_FILE_NAME: &str = "jojoba.zip";
pub(crate) const CPS3_JOJOBANR1_BOOT_FLASH_MEMBER_PATH: &str = "jojoba_japan_nocd.29f400.u2";

const JOJOBANR1_SIMM_MEMBERS: [Cps3NoCdSimmMember; 32] = [
    Cps3NoCdSimmMember::new(
        1,
        0,
        "jojobane/jojoba-simm1.0",
        "f1aacbe061e3bcade5cca34435c3f86aec5f1499",
    ),
    Cps3NoCdSimmMember::new(
        1,
        1,
        "jojoban/jojoba-simm1.1",
        "bfee627ebb7cb7b28216527b17e1b06a4e6f19f4",
    ),
    Cps3NoCdSimmMember::new(
        1,
        2,
        "jojobane/jojoba-simm1.2",
        "70468cae67c009a80b45954c2a30794577343c77",
    ),
    Cps3NoCdSimmMember::new(
        1,
        3,
        "jojoban/jojoba-simm1.3",
        "55616e009b007180d1ac6290c8da44b0d864a494",
    ),
    Cps3NoCdSimmMember::new(
        2,
        0,
        "jojobane/jojoba-simm2.0",
        "167bec0dccfc2f91cb10cb1e2631ee619b3eb9fe",
    ),
    Cps3NoCdSimmMember::new(
        2,
        1,
        "jojoban/jojoba-simm2.1",
        "08c462219796baa3ec28d78d038a18187cd838bb",
    ),
    Cps3NoCdSimmMember::new(
        2,
        2,
        "jojobane/jojoba-simm2.2",
        "d0416a75d395926041f90a3d34edb96a080acfd6",
    ),
    Cps3NoCdSimmMember::new(
        2,
        3,
        "jojoban/jojoba-simm2.3",
        "89f77ddd6286709182a676fd9bd6c333a3b16271",
    ),
    Cps3NoCdSimmMember::new(
        3,
        0,
        "jojoba-simm3.0",
        "f198007375be65e89856d64ee2b3857a18b4eab8",
    ),
    Cps3NoCdSimmMember::new(
        3,
        1,
        "jojoba-simm3.1",
        "54e90cd334d13e2c74305c6b87ebce1365ef3d59",
    ),
    Cps3NoCdSimmMember::new(
        3,
        2,
        "jojoba-simm3.2",
        "fb89d5784250538ad17fd527267b513afb6eca20",
    ),
    Cps3NoCdSimmMember::new(
        3,
        3,
        "jojoba-simm3.3",
        "0d64d97167d4e669d7e4f3a388f9d5ec1e18ed42",
    ),
    Cps3NoCdSimmMember::new(
        3,
        4,
        "jojoba-simm3.4",
        "533d62759ecece10c711d99bfca403e5cba279b5",
    ),
    Cps3NoCdSimmMember::new(
        3,
        5,
        "jojoba-simm3.5",
        "3bd8376304ffc974fb8031eac8bebff27969538c",
    ),
    Cps3NoCdSimmMember::new(
        3,
        6,
        "jojoba-simm3.6",
        "9b403260e8fbdacaa5369ab79fc05855cc6a6bdb",
    ),
    Cps3NoCdSimmMember::new(
        3,
        7,
        "jojoba-simm3.7",
        "1debecda5f282f2a1dd17e887e522a4d00c5dc9d",
    ),
    Cps3NoCdSimmMember::new(
        4,
        0,
        "jojoba-simm4.0",
        "696b2ec66f3c197817a60f507a1b4c78db37f488",
    ),
    Cps3NoCdSimmMember::new(
        4,
        1,
        "jojoba-simm4.1",
        "363d769b0b066ce139125426d2da6dfa15d1eb28",
    ),
    Cps3NoCdSimmMember::new(
        4,
        2,
        "jojoba-simm4.2",
        "8fcc350da20e3e59fa76fa14e10f2c47233ba9dc",
    ),
    Cps3NoCdSimmMember::new(
        4,
        3,
        "jojoba-simm4.3",
        "5d267679e61c0fb592ad5f696d3c06ec1746d0b3",
    ),
    Cps3NoCdSimmMember::new(
        4,
        4,
        "jojoba-simm4.4",
        "665b867bab928be183c2006527e55f9b8ec4a271",
    ),
    Cps3NoCdSimmMember::new(
        4,
        5,
        "jojoba-simm4.5",
        "8478662dc9db20d9a186d315a883bd1cbb5e5000",
    ),
    Cps3NoCdSimmMember::new(
        4,
        6,
        "jojoba-simm4.6",
        "ccc74edeca6abdd86fc1cf42ececa1ea393b3261",
    ),
    Cps3NoCdSimmMember::new(
        4,
        7,
        "jojoba-simm4.7",
        "e62080c8461775c1e180400dfb44414679fd0fc1",
    ),
    Cps3NoCdSimmMember::new(
        5,
        0,
        "jojoba-simm5.0",
        "dea87a73a11b8edd27c3c9c5ab2af295cb5508f9",
    ),
    Cps3NoCdSimmMember::new(
        5,
        1,
        "jojoba-simm5.1",
        "b347707b1e5bc71d28b282273f893592e5f9e333",
    ),
    Cps3NoCdSimmMember::new(
        5,
        2,
        "jojoba-simm5.2",
        "0b5a3a2ffe1b3c0ca765dcedc297e78e5928302b",
    ),
    Cps3NoCdSimmMember::new(
        5,
        3,
        "jojoba-simm5.3",
        "62cc9a1920047863205544b77344ee18f310f084",
    ),
    Cps3NoCdSimmMember::new(
        5,
        4,
        "jojoba-simm5.4",
        "e2637d3486f168ce44e0a00413d38960cb86db4c",
    ),
    Cps3NoCdSimmMember::new(
        5,
        5,
        "jojoba-simm5.5",
        "c18bda61fa005d9174a27b7b7d324004262a4525",
    ),
    Cps3NoCdSimmMember::new(
        5,
        6,
        "jojoba-simm5.6",
        "3a5965b3197517932c8aa4c07a6ea6a190a338d7",
    ),
    Cps3NoCdSimmMember::new(
        5,
        7,
        "jojoba-simm5.7",
        "c461f3f76a83592b36b29afb316679a7c8972404",
    ),
];
const JOJOBANR1_DEFINITION: Cps3NoCdProfileDefinition = Cps3NoCdProfileDefinition {
    manifest_id: CPS3_JOJOBANR1_RESEARCH_MANIFEST_ID,
    manifest_revision: CPS3_JOJOBANR1_RESEARCH_MANIFEST_REVISION,
    selected_set_id: CPS3_JOJOBANR1_RESEARCH_SET_ID,
    archive_id: CPS3_JOJOBANR1_RESEARCH_ARCHIVE_ID,
    archive_file_name: CPS3_JOJOBANR1_RESEARCH_ARCHIVE_FILE_NAME,
    boot_flash_member_path: CPS3_JOJOBANR1_BOOT_FLASH_MEMBER_PATH,
    boot_flash_sha1: "ba07190e7662937fc267f07285c51e99a45c061e",
    simm_members: &JOJOBANR1_SIMM_MEMBERS,
};

pub fn jojobanr1_research_board_manifest()
-> Result<Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError> {
    build_no_cd_research_board_manifest(&JOJOBANR1_DEFINITION)
}

pub fn jojobanr1_security_profile() -> Result<Cps3SecurityProfile, Cps3NoCdResearchError> {
    security_profile_for_definition(&JOJOBANR1_DEFINITION)
}

pub const CPS3_SFIII3N_RESEARCH_MANIFEST_ID: &str = "sfiii3n.cps3.research";
pub const CPS3_SFIII3N_RESEARCH_MANIFEST_REVISION: u32 = 1;
pub const CPS3_SFIII3N_RESEARCH_SET_ID: &str = "sfiii3n";
pub const CPS3_SFIII3N_RESEARCH_ARCHIVE_ID: &str = "sfiii3";
pub const CPS3_SFIII3N_RESEARCH_ARCHIVE_FILE_NAME: &str = "sfiii3.zip";
pub const CPS3_SFIII3N_BOOT_FLASH_MEMBER_PATH: &str = "sfiii3_japan_nocd.29f400.u2";
pub const CPS3_SFIII3N_BOOT_FLASH_BYTE_LEN: usize = 0x0008_0000;
pub const CPS3_SFIII3N_SIMM_LANE_BYTE_LEN: usize = 0x0020_0000;
pub const CPS3_SFIII3N_PROGRAM_SIMM_BYTE_LEN: usize = CPS3_SFIII3N_SIMM_LANE_BYTE_LEN * 4;

const SFIII3N_SIMM_MEMBERS: [Cps3NoCdSimmMember; 40] = [
    Cps3NoCdSimmMember::new(
        1,
        0,
        "sfiii3n/sfiii3-simm1.0",
        "dba1f77c46e80317e3279298411154dfb6db2309",
    ),
    Cps3NoCdSimmMember::new(
        1,
        1,
        "sfiii3n/sfiii3-simm1.1",
        "a289237957ea1c7f58b1c65e24c54ceb34cb1712",
    ),
    Cps3NoCdSimmMember::new(
        1,
        2,
        "sfiii3n/sfiii3-simm1.2",
        "e0861bcd3c4f865474d7ce47aa9eeec7b3d28da6",
    ),
    Cps3NoCdSimmMember::new(
        1,
        3,
        "sfiii3n/sfiii3-simm1.3",
        "7cd241641c943df446e2c75b88b5cf2d2ebf7b2e",
    ),
    Cps3NoCdSimmMember::new(
        2,
        0,
        "sfiii3-simm2.0",
        "d89f6a6585b76692d57d337f0f8186398fb056da",
    ),
    Cps3NoCdSimmMember::new(
        2,
        1,
        "sfiii3-simm2.1",
        "8e81e66b5a4f45ae14b070a491bde47a6a74499f",
    ),
    Cps3NoCdSimmMember::new(
        2,
        2,
        "sfiii3-simm2.2",
        "06d5a54874d4bf100b776131ec9060da209ad037",
    ),
    Cps3NoCdSimmMember::new(
        2,
        3,
        "sfiii3-simm2.3",
        "bbc21ed6ff6220ff6017a3f02ebd9a341fbc9040",
    ),
    Cps3NoCdSimmMember::new(
        3,
        0,
        "sfiii3-simm3.0",
        "3f409df28c24dd7221966b5340d59898ea756b6f",
    ),
    Cps3NoCdSimmMember::new(
        3,
        1,
        "sfiii3-simm3.1",
        "2191781ae4d726cab28de97f27efa4a13f3bdd69",
    ),
    Cps3NoCdSimmMember::new(
        3,
        2,
        "sfiii3-simm3.2",
        "af6a0dca77e5181c9f20533a06760a782c5fd51d",
    ),
    Cps3NoCdSimmMember::new(
        3,
        3,
        "sfiii3-simm3.3",
        "294604cacdc24261aec4d39e489de91c41fa1758",
    ),
    Cps3NoCdSimmMember::new(
        3,
        4,
        "sfiii3-simm3.4",
        "3813852c5a4a5355ef739ca8f0913bbd390b984b",
    ),
    Cps3NoCdSimmMember::new(
        3,
        5,
        "sfiii3-simm3.5",
        "5b9b6eab3e99ff3e1d7c1f50b9d8bc6a81f3f8a9",
    ),
    Cps3NoCdSimmMember::new(
        3,
        6,
        "sfiii3-simm3.6",
        "de189b0b8f42bc7dd89983e62bc2ecb4237b3277",
    ),
    Cps3NoCdSimmMember::new(
        3,
        7,
        "sfiii3-simm3.7",
        "e0fb68fcb0e445f824c62fa828d6e1dcd7e3683a",
    ),
    Cps3NoCdSimmMember::new(
        4,
        0,
        "sfiii3-simm4.0",
        "3327ad7c2623c119bf728af717ea2ce3b74673a9",
    ),
    Cps3NoCdSimmMember::new(
        4,
        1,
        "sfiii3-simm4.1",
        "b7b284e2f16f46d46bcfaae779b232c5b980924f",
    ),
    Cps3NoCdSimmMember::new(
        4,
        2,
        "sfiii3-simm4.2",
        "100c9db9f00ecd88d518076f5a0822e6ac3695b3",
    ),
    Cps3NoCdSimmMember::new(
        4,
        3,
        "sfiii3-simm4.3",
        "2c0b4288b5ebc5e54d9e782dfc39eb8c78fd4c21",
    ),
    Cps3NoCdSimmMember::new(
        4,
        4,
        "sfiii3-simm4.4",
        "56a579520a8ce2abbf36be57777f024e80474eee",
    ),
    Cps3NoCdSimmMember::new(
        4,
        5,
        "sfiii3-simm4.5",
        "9aba83c18cfc099a5ce18793119bff0c2b9c777f",
    ),
    Cps3NoCdSimmMember::new(
        4,
        6,
        "sfiii3-simm4.6",
        "c84629e32fbf47cb7b5b4ee7555bfc2ac9b3857f",
    ),
    Cps3NoCdSimmMember::new(
        4,
        7,
        "sfiii3-simm4.7",
        "0f039944d0c2305999ed5dbd351c3eb87812dc3b",
    ),
    Cps3NoCdSimmMember::new(
        5,
        0,
        "sfiii3-simm5.0",
        "d265475244099d0ec153059986f3445c7bd910a3",
    ),
    Cps3NoCdSimmMember::new(
        5,
        1,
        "sfiii3-simm5.1",
        "c94237f30e05bfcb2e23945530c812d9e4c73416",
    ),
    Cps3NoCdSimmMember::new(
        5,
        2,
        "sfiii3-simm5.2",
        "c76b7c559a1d5558138afbc796249efa2f49f6a8",
    ),
    Cps3NoCdSimmMember::new(
        5,
        3,
        "sfiii3-simm5.3",
        "4c18a569c26524a492ecd6f4c8b3c8e803a077d3",
    ),
    Cps3NoCdSimmMember::new(
        5,
        4,
        "sfiii3-simm5.4",
        "a69577cc5399fcf0a24548661168f27f3e7e8e40",
    ),
    Cps3NoCdSimmMember::new(
        5,
        5,
        "sfiii3-simm5.5",
        "f8bda399f87be2497b7ac39e9661f9863bf4f873",
    ),
    Cps3NoCdSimmMember::new(
        5,
        6,
        "sfiii3-simm5.6",
        "748b5c91f15777b85d8c1d35b685cd90d3185ec6",
    ),
    Cps3NoCdSimmMember::new(
        5,
        7,
        "sfiii3-simm5.7",
        "63dc30c6904ca2f58d229249bee5eef51fafa158",
    ),
    Cps3NoCdSimmMember::new(
        6,
        0,
        "sfiii3-simm6.0",
        "fd3d08295342635b2136e48d543c9350d287bb22",
    ),
    Cps3NoCdSimmMember::new(
        6,
        1,
        "sfiii3-simm6.1",
        "ac9f8353a4c356ef98aa7c226baba00b01f5a80f",
    ),
    Cps3NoCdSimmMember::new(
        6,
        2,
        "sfiii3-simm6.2",
        "636f4c04962bc1e1ddb29d2e01244b00389b234f",
    ),
    Cps3NoCdSimmMember::new(
        6,
        3,
        "sfiii3-simm6.3",
        "2acc639e2c0c53bf24096b8620eab090bc25d03b",
    ),
    Cps3NoCdSimmMember::new(
        6,
        4,
        "sfiii3-simm6.4",
        "7d13a0fea1ef719dd2ff77dfb547d53c6023cc9e",
    ),
    Cps3NoCdSimmMember::new(
        6,
        5,
        "sfiii3-simm6.5",
        "564e4934f89ed3b92a4c4874519f8f00f3b48696",
    ),
    Cps3NoCdSimmMember::new(
        6,
        6,
        "sfiii3-simm6.6",
        "885db658132aa27926df617ec2d2a1f38abdbb60",
    ),
    Cps3NoCdSimmMember::new(
        6,
        7,
        "sfiii3-simm6.7",
        "248ddace21ed4736a56e92f77cc6ad219d7fef0b",
    ),
];
const SFIII3N_DEFINITION: Cps3NoCdProfileDefinition = Cps3NoCdProfileDefinition {
    manifest_id: CPS3_SFIII3N_RESEARCH_MANIFEST_ID,
    manifest_revision: CPS3_SFIII3N_RESEARCH_MANIFEST_REVISION,
    selected_set_id: CPS3_SFIII3N_RESEARCH_SET_ID,
    archive_id: CPS3_SFIII3N_RESEARCH_ARCHIVE_ID,
    archive_file_name: CPS3_SFIII3N_RESEARCH_ARCHIVE_FILE_NAME,
    boot_flash_member_path: CPS3_SFIII3N_BOOT_FLASH_MEMBER_PATH,
    boot_flash_sha1: "60b4b9adeb030a33059d74fdf03873029e465b52",
    simm_members: &SFIII3N_SIMM_MEMBERS,
};

pub fn sfiii3n_research_board_manifest()
-> Result<Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError> {
    build_no_cd_research_board_manifest(&SFIII3N_DEFINITION)
}

pub fn sfiii3n_security_profile() -> Result<Cps3SecurityProfile, Cps3NoCdResearchError> {
    security_profile_for_definition(&SFIII3N_DEFINITION)
}

#[cfg(test)]
mod fixed_security_profile_tests {
    use super::{sfiii2n_security_profile, sfiii3n_security_profile};
    use crate::Cps3SecurityTransform;

    #[test]
    fn fixed_profiles_mask_second_impact_program_simm_opcodes_only() {
        let second_impact = sfiii2n_security_profile().expect("the fixed profile is valid");
        assert_eq!(
            second_impact.boot_flash().transform(),
            Cps3SecurityTransform::AddressMaskXor
        );
        assert_eq!(
            second_impact.simm1().range().transform(),
            Cps3SecurityTransform::AddressMaskXorOpcodesOnly
        );
        assert_eq!(
            second_impact
                .simm2()
                .expect("the fixed profile declares SIMM 2")
                .range()
                .transform(),
            Cps3SecurityTransform::AddressMaskXorOpcodesOnly
        );

        let third_strike = sfiii3n_security_profile().expect("the fixed profile is valid");
        assert_eq!(
            third_strike.simm1().range().transform(),
            Cps3SecurityTransform::AddressMaskXor
        );
    }
}

pub const CPS3_REDEARTHN_RESEARCH_MANIFEST_ID: &str = "redearthn.cps3.research";
pub const CPS3_REDEARTHN_RESEARCH_MANIFEST_REVISION: u32 = 1;
pub const CPS3_REDEARTHN_RESEARCH_SET_ID: &str = "redearthn";
pub const CPS3_REDEARTHN_RESEARCH_ARCHIVE_ID: &str = "redearth";
pub const CPS3_REDEARTHN_RESEARCH_ARCHIVE_FILE_NAME: &str = "redearth.zip";
pub const CPS3_REDEARTHN_BOOT_FLASH_MEMBER_PATH: &str = "redearth_asia_nocd.29f400.u2";
pub const CPS3_REDEARTHN_BOOT_FLASH_BYTE_LEN: usize = 0x0008_0000;
pub const CPS3_REDEARTHN_SIMM_LANE_BYTE_LEN: usize = 0x0020_0000;
pub const CPS3_REDEARTHN_PROGRAM_SIMM_BYTE_LEN: usize = CPS3_REDEARTHN_SIMM_LANE_BYTE_LEN * 4;

/// Oracle member layout for MAME `redearthn` (Asia no-CD). Research-only; not wired into product.
const REDEARTHN_SIMM_MEMBERS: [Cps3NoCdSimmMember; 22] = [
    Cps3NoCdSimmMember::new(
        1,
        0,
        "redearth-simm1.0",
        "b3aa4f7d3fae84e8821417ccde9528d3eda2b7a6",
    ),
    Cps3NoCdSimmMember::new(
        1,
        1,
        "redearth-simm1.1",
        "5c63d10bdbce52d50b6dde14d4a0f1369383d656",
    ),
    Cps3NoCdSimmMember::new(
        1,
        2,
        "redearth-simm1.2",
        "a94310eb4777f908d87e9d90969db8504b4140ff",
    ),
    Cps3NoCdSimmMember::new(
        1,
        3,
        "redearth-simm1.3",
        "d65c6e8378a91828474a16a3bbcd13c4b3b15f13",
    ),
    Cps3NoCdSimmMember::new(
        3,
        0,
        "redearth-simm3.0",
        "922b1abf80a4a89f35279b66311a7369d3965bd0",
    ),
    Cps3NoCdSimmMember::new(
        3,
        1,
        "redearth-simm3.1",
        "75699fa6efe5bec335e4b02e15b3c45726b68fa8",
    ),
    Cps3NoCdSimmMember::new(
        3,
        2,
        "redearth-simm3.2",
        "33871ab56dc1cd24441389d53e43fb8e43b149d9",
    ),
    Cps3NoCdSimmMember::new(
        3,
        3,
        "redearth-simm3.3",
        "ab7744709615081440bee72f4080d6fd5b938668",
    ),
    Cps3NoCdSimmMember::new(
        3,
        4,
        "redearth-simm3.4",
        "7042a590c2b7ec55323062127e254da3cdc790a1",
    ),
    Cps3NoCdSimmMember::new(
        3,
        5,
        "redearth-simm3.5",
        "c6a92ec86eb24485f1db530e0e78f647e8432231",
    ),
    Cps3NoCdSimmMember::new(
        3,
        6,
        "redearth-simm3.6",
        "fd760e237c2e5fb2da45e32a1c12fd3defb4c3e4",
    ),
    Cps3NoCdSimmMember::new(
        3,
        7,
        "redearth-simm3.7",
        "4b3ccb6f91568f95f04ede6c574144918d131201",
    ),
    Cps3NoCdSimmMember::new(
        4,
        0,
        "redearth-simm4.0",
        "4847d971bff70a2aeed4599e1201c7ec9677da60",
    ),
    Cps3NoCdSimmMember::new(
        4,
        1,
        "redearth-simm4.1",
        "b21f95b05cd99749bd3f25cc71b2671c2026847b",
    ),
    Cps3NoCdSimmMember::new(
        4,
        2,
        "redearth-simm4.2",
        "63a269d76bac332c2e991d0f6a20c35e0e88680a",
    ),
    Cps3NoCdSimmMember::new(
        4,
        3,
        "redearth-simm4.3",
        "2e9228729b27a6113d9f2e42af310a834979f714",
    ),
    Cps3NoCdSimmMember::new(
        4,
        4,
        "redearth-simm4.4",
        "b232baaa8edc8db18f8a3bdcc2d38fe984a94a34",
    ),
    Cps3NoCdSimmMember::new(
        4,
        5,
        "redearth-simm4.5",
        "55ee8ef95751f5a509fb126513e1b2a70a3414e5",
    ),
    Cps3NoCdSimmMember::new(
        4,
        6,
        "redearth-simm4.6",
        "aa312f80c2d7759d18d1aa8d416cf932b2850824",
    ),
    Cps3NoCdSimmMember::new(
        4,
        7,
        "redearth-simm4.7",
        "c60d8042136d74e547f668ad787cae529c42eed9",
    ),
    Cps3NoCdSimmMember::new(
        5,
        0,
        "redearth-simm5.0",
        "250fb92254c9e7ff5bc8dbeea5872f8a771dc9bd",
    ),
    Cps3NoCdSimmMember::new(
        5,
        1,
        "redearth-simm5.1",
        "2ff1081dc99bb7c2f1e036f4c112137c96b83d23",
    ),
];

const REDEARTHN_DEFINITION: Cps3NoCdProfileDefinition = Cps3NoCdProfileDefinition {
    manifest_id: CPS3_REDEARTHN_RESEARCH_MANIFEST_ID,
    manifest_revision: CPS3_REDEARTHN_RESEARCH_MANIFEST_REVISION,
    selected_set_id: CPS3_REDEARTHN_RESEARCH_SET_ID,
    archive_id: CPS3_REDEARTHN_RESEARCH_ARCHIVE_ID,
    archive_file_name: CPS3_REDEARTHN_RESEARCH_ARCHIVE_FILE_NAME,
    boot_flash_member_path: CPS3_REDEARTHN_BOOT_FLASH_MEMBER_PATH,
    boot_flash_sha1: "660ca716960ec761038e5ad4de636be13b0dddd8",
    simm_members: &REDEARTHN_SIMM_MEMBERS,
};

pub fn redearthn_research_board_manifest()
-> Result<Cps3NoCdResearchBoardManifest, Cps3NoCdResearchError> {
    build_no_cd_research_board_manifest(&REDEARTHN_DEFINITION)
}

pub fn redearthn_security_profile() -> Result<Cps3SecurityProfile, Cps3NoCdResearchError> {
    security_profile_for_definition(&REDEARTHN_DEFINITION)
}

#[cfg(test)]
mod tests {
    use super::{
        CPS3_JOJOBANR1_RESEARCH_SET_ID, CPS3_JOJON_RESEARCH_SET_ID, CPS3_REDEARTHN_RESEARCH_SET_ID,
        CPS3_SFIII2N_RESEARCH_SET_ID, CPS3_SFIII3N_RESEARCH_SET_ID, CPS3_SFIIIN_RESEARCH_SET_ID,
        jojobanr1_research_board_manifest, jojon_research_board_manifest,
        redearthn_research_board_manifest, sfiii2n_research_board_manifest,
        sfiii3n_research_board_manifest, sfiiin_research_board_manifest,
    };

    #[test]
    fn fixed_no_cd_profiles_keep_distinct_set_identity_and_media_shape() {
        let sfiiin = sfiiin_research_board_manifest().expect("sfiiin definition is valid");
        assert_eq!(sfiiin.selected_set_id(), CPS3_SFIIIN_RESEARCH_SET_ID);
        assert_eq!(sfiiin.installed_media_manifest().simm_lanes().len(), 22);
        let sfiii2n = sfiii2n_research_board_manifest().expect("sfiii2n definition is valid");
        assert_eq!(sfiii2n.selected_set_id(), CPS3_SFIII2N_RESEARCH_SET_ID);
        assert_eq!(sfiii2n.installed_media_manifest().simm_lanes().len(), 32);
        let jojon = jojon_research_board_manifest().expect("jojon definition is valid");
        assert_eq!(jojon.selected_set_id(), CPS3_JOJON_RESEARCH_SET_ID);
        assert_eq!(jojon.installed_media_manifest().simm_lanes().len(), 26);
        let jojobanr1 = jojobanr1_research_board_manifest().expect("jojobanr1 definition is valid");
        assert_eq!(jojobanr1.selected_set_id(), CPS3_JOJOBANR1_RESEARCH_SET_ID);
        assert_eq!(jojobanr1.installed_media_manifest().simm_lanes().len(), 32);
        let redearthn = redearthn_research_board_manifest().expect("redearthn definition is valid");
        assert_eq!(redearthn.selected_set_id(), CPS3_REDEARTHN_RESEARCH_SET_ID);
        assert_eq!(redearthn.installed_media_manifest().simm_lanes().len(), 22);
        assert_eq!(
            redearthn
                .installed_media_manifest()
                .boot_flash()
                .member_path(),
            "redearth_asia_nocd.29f400.u2"
        );
        let sfiii3n = sfiii3n_research_board_manifest().expect("sfiii3n definition is valid");
        assert_eq!(sfiii3n.selected_set_id(), CPS3_SFIII3N_RESEARCH_SET_ID);
        assert_eq!(sfiii3n.installed_media_manifest().simm_lanes().len(), 40);
    }
}
