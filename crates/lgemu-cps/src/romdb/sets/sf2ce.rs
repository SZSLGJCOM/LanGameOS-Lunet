use super::super::{
    CPS1_12MHZ_CLOCK_PROFILE, CPS1_TWO_PLAYER_SIX_BUTTON_INPUT, CpsArchiveMemberScope,
    CpsAudioBoardProfile, CpsDisplayRotation, CpsEepromProfile, CpsLayout,
    CpsOptionalPeripheralProfile, CpsProtectionProfile, CpsRuntimeProfile, CpsVideoProfile,
    LoadSpan, RegionSpec, RomFileSpec, RomRegion,
};

const PROGRAM_REGION_LEN: usize = 0x400000;
const GFX_REGION_LEN: usize = 0x600000;
const AUDIO_CPU_REGION_LEN: usize = 0x18000;
const OKI_REGION_LEN: usize = 0x40000;

const REGIONS: &[RegionSpec] = &[
    RegionSpec {
        region: RomRegion::Program,
        len: PROGRAM_REGION_LEN,
        fill: 0,
    },
    RegionSpec {
        region: RomRegion::Gfx,
        len: GFX_REGION_LEN,
        fill: 0,
    },
    RegionSpec {
        region: RomRegion::AudioCpu,
        len: AUDIO_CPU_REGION_LEN,
        fill: 0,
    },
    RegionSpec {
        region: RomRegion::Oki,
        len: OKI_REGION_LEN,
        fill: 0,
    },
];

macro_rules! load16_word_swapped {
    ($name:literal, $crc:literal, $sha1:literal, $target:literal) => {
        RomFileSpec {
            name: $name,
            len: 0x80000,
            crc32: $crc,
            sha1: Some($sha1),
            loads: &[LoadSpan {
                region: RomRegion::Program,
                source_offset: 0,
                target_offset: $target,
                len: 0x80000,
                group: 2,
                stride: 2,
                reverse_group: true,
            }],
        }
    };
}

macro_rules! load64_word {
    ($name:literal, $crc:literal, $sha1:literal, $target:literal) => {
        RomFileSpec {
            name: $name,
            len: 0x80000,
            crc32: $crc,
            sha1: Some($sha1),
            loads: &[LoadSpan {
                region: RomRegion::Gfx,
                source_offset: 0,
                target_offset: $target,
                len: 0x80000,
                group: 2,
                stride: 8,
                reverse_group: false,
            }],
        }
    };
}

const FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "s92e_23b.8f",
        0x0aaa_1a3a,
        "774a2b52f7c1876c0e10d8d57a0850ad2d016cf6",
        0x000000
    ),
    load16_word_swapped!(
        "s92_22b.7f",
        0x2bbe_15ed,
        "a8e2edef62fa99c5ef701b28bfb6bc42f3af183d",
        0x080000
    ),
    load16_word_swapped!(
        "s92_21a.6f",
        0x925a_7877,
        "1960dca35f0ca6f2b399a9fccfbc0132ac6425d1",
        0x100000
    ),
    load64_word!(
        "s92-1m.3a",
        0x03b0_d852,
        "f370f25c96ad2b94f8c53d6b7139100285a25bef",
        0x000000
    ),
    load64_word!(
        "s92-3m.5a",
        0x8402_89ec,
        "2fb42a242f60ba7e74009b5a90eb26e035ba1e82",
        0x000002
    ),
    load64_word!(
        "s92-2m.4a",
        0xcdb5_f027,
        "4c7d944fef200fdfcaf57758b901b5511188ed2e",
        0x000004
    ),
    load64_word!(
        "s92-4m.6a",
        0xe279_9472,
        "27d3796429338d82a8de246a0ea06dd487a87768",
        0x000006
    ),
    load64_word!(
        "s92-5m.7a",
        0xba8a_2761,
        "4b696d66c51611e43522bed752654314e76d33b6",
        0x200000
    ),
    load64_word!(
        "s92-7m.9a",
        0xe584_bfb5,
        "ebdf1f5e2638eed3a65dda82b1ed9151a355f4c9",
        0x200002
    ),
    load64_word!(
        "s92-6m.8a",
        0x21e3_f87d,
        "4a4961bb68c3a1ce15f9d393d9c03ecb2466cc29",
        0x200004
    ),
    load64_word!(
        "s92-8m.10a",
        0xbefc_47df,
        "520390420da3a0271ba90b0a933e65143265e5cf",
        0x200006
    ),
    load64_word!(
        "s92-10m.3c",
        0x9606_87d5,
        "2868c31121b1c7564e9767b9a19cdbf655c7ed1d",
        0x400000
    ),
    load64_word!(
        "s92-12m.5c",
        0x978e_cd18,
        "648a59706b93c84b4206a968ecbdc3e834c476f6",
        0x400002
    ),
    load64_word!(
        "s92-11m.4c",
        0xd6ec_9a0a,
        "ed6143f8737013b6ef1684e37c05e037e7a80dae",
        0x400004
    ),
    load64_word!(
        "s92-13m.6c",
        0xed2c_67f6,
        "0083c0ffaf6fe7659ff0cf822be4346cd6e61329",
        0x400006
    ),
    RomFileSpec {
        name: "s92_09.11a",
        len: 0x10000,
        crc32: 0x08f6_b60e,
        sha1: Some("8258fcaca4ac419312531eec67079b97f471179c"),
        loads: &[
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0,
                target_offset: 0,
                len: 0x8000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0x8000,
                target_offset: 0x10000,
                len: 0x8000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
        ],
    },
    RomFileSpec {
        name: "s92_18.11c",
        len: 0x20000,
        crc32: 0x7f16_2009,
        sha1: Some("346bf42992b4c36c593e21901e22c87ae4a7d86d"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "s92_19.12c",
        len: 0x20000,
        crc32: 0xbead_e53f,
        sha1: Some("277c397dc12752719ec6b47d2224750bd1c07f79"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0x20000,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
];

const RUNTIME_PROFILE: CpsRuntimeProfile = CpsRuntimeProfile {
    clocks: CPS1_12MHZ_CLOCK_PROFILE,
    input: CPS1_TWO_PLAYER_SIX_BUTTON_INPUT,
    audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
    eeprom: CpsEepromProfile::NotPresent,
    protection: CpsProtectionProfile::CpsB21DefMultiply,
    optional_peripherals: CpsOptionalPeripheralProfile::None,
    video: CpsVideoProfile::CpsB21DefS9263B,
    display_rotation: CpsDisplayRotation::None,
    dip_switches: [0xff, 0xfc, 0x9f],
};

pub const SF2CE_LAYOUT: CpsLayout = CpsLayout {
    id: "sf2ce",
    title: "Street Fighter II': Champion Edition (World 920513)",
    parent: None,
    board: "CPS-B-21/S9263B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: FILES,
};

/// MAME `sf2cet` (`ROM_START( sf2cet )`): parent files with the clone program ROMs
/// s92t_23a.8f, s92_22a.7f.
const SF2CET_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "s92t_23a.8f",
        0xd7c2_8ade,
        "4fe8201d8861f9ea9c62fd97b7396bc180a9f3ce",
        0x000000
    ),
    load16_word_swapped!(
        "s92_22a.7f",
        0x99f1_cca4,
        "64111eba81d743fc3fd51d7a89cd0b2eefcc900d",
        0x080000
    ),
    load16_word_swapped!(
        "s92_21a.6f",
        0x925a_7877,
        "1960dca35f0ca6f2b399a9fccfbc0132ac6425d1",
        0x100000
    ),
    load64_word!(
        "s92-1m.3a",
        0x03b0_d852,
        "f370f25c96ad2b94f8c53d6b7139100285a25bef",
        0x000000
    ),
    load64_word!(
        "s92-3m.5a",
        0x8402_89ec,
        "2fb42a242f60ba7e74009b5a90eb26e035ba1e82",
        0x000002
    ),
    load64_word!(
        "s92-2m.4a",
        0xcdb5_f027,
        "4c7d944fef200fdfcaf57758b901b5511188ed2e",
        0x000004
    ),
    load64_word!(
        "s92-4m.6a",
        0xe279_9472,
        "27d3796429338d82a8de246a0ea06dd487a87768",
        0x000006
    ),
    load64_word!(
        "s92-5m.7a",
        0xba8a_2761,
        "4b696d66c51611e43522bed752654314e76d33b6",
        0x200000
    ),
    load64_word!(
        "s92-7m.9a",
        0xe584_bfb5,
        "ebdf1f5e2638eed3a65dda82b1ed9151a355f4c9",
        0x200002
    ),
    load64_word!(
        "s92-6m.8a",
        0x21e3_f87d,
        "4a4961bb68c3a1ce15f9d393d9c03ecb2466cc29",
        0x200004
    ),
    load64_word!(
        "s92-8m.10a",
        0xbefc_47df,
        "520390420da3a0271ba90b0a933e65143265e5cf",
        0x200006
    ),
    load64_word!(
        "s92-10m.3c",
        0x9606_87d5,
        "2868c31121b1c7564e9767b9a19cdbf655c7ed1d",
        0x400000
    ),
    load64_word!(
        "s92-12m.5c",
        0x978e_cd18,
        "648a59706b93c84b4206a968ecbdc3e834c476f6",
        0x400002
    ),
    load64_word!(
        "s92-11m.4c",
        0xd6ec_9a0a,
        "ed6143f8737013b6ef1684e37c05e037e7a80dae",
        0x400004
    ),
    load64_word!(
        "s92-13m.6c",
        0xed2c_67f6,
        "0083c0ffaf6fe7659ff0cf822be4346cd6e61329",
        0x400006
    ),
    RomFileSpec {
        name: "s92_09.11a",
        len: 0x10000,
        crc32: 0x08f6_b60e,
        sha1: Some("8258fcaca4ac419312531eec67079b97f471179c"),
        loads: &[
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0,
                target_offset: 0,
                len: 0x8000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0x8000,
                target_offset: 0x10000,
                len: 0x8000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
        ],
    },
    RomFileSpec {
        name: "s92_18.11c",
        len: 0x20000,
        crc32: 0x7f16_2009,
        sha1: Some("346bf42992b4c36c593e21901e22c87ae4a7d86d"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "s92_19.12c",
        len: 0x20000,
        crc32: 0xbead_e53f,
        sha1: Some("277c397dc12752719ec6b47d2224750bd1c07f79"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0x20000,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
];

/// Street Fighter II': Champion Edition (Taiwan 920313): MAME `sf2cet`, clone of `sf2ce` on the same board (program ROMs only).
pub const SF2CET_LAYOUT: CpsLayout = CpsLayout {
    id: "sf2cet",
    title: "Street Fighter II': Champion Edition (Taiwan 920313)",
    parent: Some("sf2ce"),
    board: "CPS-B-21/S9263B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: SF2CET_FILES,
};

/// MAME `sf2ceuc` (`ROM_START( sf2ceuc )`): parent files with the clone program ROMs
/// s92u_23c.8f, s92_22c.7f.
const SF2CEUC_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "s92u_23c.8f",
        0x0a8b_6aa2,
        "a19871271172119e1cf1ff47700bb1917b08514b",
        0x000000
    ),
    load16_word_swapped!(
        "s92_22c.7f",
        0x5fd8_630b,
        "f0ef9c5ab91a4b421fb4b1747eef99c964c15de3",
        0x080000
    ),
    load16_word_swapped!(
        "s92_21a.6f",
        0x925a_7877,
        "1960dca35f0ca6f2b399a9fccfbc0132ac6425d1",
        0x100000
    ),
    load64_word!(
        "s92-1m.3a",
        0x03b0_d852,
        "f370f25c96ad2b94f8c53d6b7139100285a25bef",
        0x000000
    ),
    load64_word!(
        "s92-3m.5a",
        0x8402_89ec,
        "2fb42a242f60ba7e74009b5a90eb26e035ba1e82",
        0x000002
    ),
    load64_word!(
        "s92-2m.4a",
        0xcdb5_f027,
        "4c7d944fef200fdfcaf57758b901b5511188ed2e",
        0x000004
    ),
    load64_word!(
        "s92-4m.6a",
        0xe279_9472,
        "27d3796429338d82a8de246a0ea06dd487a87768",
        0x000006
    ),
    load64_word!(
        "s92-5m.7a",
        0xba8a_2761,
        "4b696d66c51611e43522bed752654314e76d33b6",
        0x200000
    ),
    load64_word!(
        "s92-7m.9a",
        0xe584_bfb5,
        "ebdf1f5e2638eed3a65dda82b1ed9151a355f4c9",
        0x200002
    ),
    load64_word!(
        "s92-6m.8a",
        0x21e3_f87d,
        "4a4961bb68c3a1ce15f9d393d9c03ecb2466cc29",
        0x200004
    ),
    load64_word!(
        "s92-8m.10a",
        0xbefc_47df,
        "520390420da3a0271ba90b0a933e65143265e5cf",
        0x200006
    ),
    load64_word!(
        "s92-10m.3c",
        0x9606_87d5,
        "2868c31121b1c7564e9767b9a19cdbf655c7ed1d",
        0x400000
    ),
    load64_word!(
        "s92-12m.5c",
        0x978e_cd18,
        "648a59706b93c84b4206a968ecbdc3e834c476f6",
        0x400002
    ),
    load64_word!(
        "s92-11m.4c",
        0xd6ec_9a0a,
        "ed6143f8737013b6ef1684e37c05e037e7a80dae",
        0x400004
    ),
    load64_word!(
        "s92-13m.6c",
        0xed2c_67f6,
        "0083c0ffaf6fe7659ff0cf822be4346cd6e61329",
        0x400006
    ),
    RomFileSpec {
        name: "s92_09.11a",
        len: 0x10000,
        crc32: 0x08f6_b60e,
        sha1: Some("8258fcaca4ac419312531eec67079b97f471179c"),
        loads: &[
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0,
                target_offset: 0,
                len: 0x8000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0x8000,
                target_offset: 0x10000,
                len: 0x8000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
        ],
    },
    RomFileSpec {
        name: "s92_18.11c",
        len: 0x20000,
        crc32: 0x7f16_2009,
        sha1: Some("346bf42992b4c36c593e21901e22c87ae4a7d86d"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "s92_19.12c",
        len: 0x20000,
        crc32: 0xbead_e53f,
        sha1: Some("277c397dc12752719ec6b47d2224750bd1c07f79"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0x20000,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
];

/// Street Fighter II': Champion Edition (USA 920803): MAME `sf2ceuc`, clone of `sf2ce` on the same board (program ROMs only).
pub const SF2CEUC_LAYOUT: CpsLayout = CpsLayout {
    id: "sf2ceuc",
    title: "Street Fighter II': Champion Edition (USA 920803)",
    parent: Some("sf2ce"),
    board: "CPS-B-21/S9263B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: SF2CEUC_FILES,
};

/// MAME `sf2ceea` (`ROM_START( sf2ceea )`): parent files with the clone program ROMs
/// s92e_23a.8f, s92_22a.7f.
const SF2CEEA_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "s92e_23a.8f",
        0x3f84_6b74,
        "c8d7a01b626771870123f1663a01a81f9c8fe582",
        0x000000
    ),
    load16_word_swapped!(
        "s92_22a.7f",
        0x99f1_cca4,
        "64111eba81d743fc3fd51d7a89cd0b2eefcc900d",
        0x080000
    ),
    load16_word_swapped!(
        "s92_21a.6f",
        0x925a_7877,
        "1960dca35f0ca6f2b399a9fccfbc0132ac6425d1",
        0x100000
    ),
    load64_word!(
        "s92-1m.3a",
        0x03b0_d852,
        "f370f25c96ad2b94f8c53d6b7139100285a25bef",
        0x000000
    ),
    load64_word!(
        "s92-3m.5a",
        0x8402_89ec,
        "2fb42a242f60ba7e74009b5a90eb26e035ba1e82",
        0x000002
    ),
    load64_word!(
        "s92-2m.4a",
        0xcdb5_f027,
        "4c7d944fef200fdfcaf57758b901b5511188ed2e",
        0x000004
    ),
    load64_word!(
        "s92-4m.6a",
        0xe279_9472,
        "27d3796429338d82a8de246a0ea06dd487a87768",
        0x000006
    ),
    load64_word!(
        "s92-5m.7a",
        0xba8a_2761,
        "4b696d66c51611e43522bed752654314e76d33b6",
        0x200000
    ),
    load64_word!(
        "s92-7m.9a",
        0xe584_bfb5,
        "ebdf1f5e2638eed3a65dda82b1ed9151a355f4c9",
        0x200002
    ),
    load64_word!(
        "s92-6m.8a",
        0x21e3_f87d,
        "4a4961bb68c3a1ce15f9d393d9c03ecb2466cc29",
        0x200004
    ),
    load64_word!(
        "s92-8m.10a",
        0xbefc_47df,
        "520390420da3a0271ba90b0a933e65143265e5cf",
        0x200006
    ),
    load64_word!(
        "s92-10m.3c",
        0x9606_87d5,
        "2868c31121b1c7564e9767b9a19cdbf655c7ed1d",
        0x400000
    ),
    load64_word!(
        "s92-12m.5c",
        0x978e_cd18,
        "648a59706b93c84b4206a968ecbdc3e834c476f6",
        0x400002
    ),
    load64_word!(
        "s92-11m.4c",
        0xd6ec_9a0a,
        "ed6143f8737013b6ef1684e37c05e037e7a80dae",
        0x400004
    ),
    load64_word!(
        "s92-13m.6c",
        0xed2c_67f6,
        "0083c0ffaf6fe7659ff0cf822be4346cd6e61329",
        0x400006
    ),
    RomFileSpec {
        name: "s92_09.11a",
        len: 0x10000,
        crc32: 0x08f6_b60e,
        sha1: Some("8258fcaca4ac419312531eec67079b97f471179c"),
        loads: &[
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0,
                target_offset: 0,
                len: 0x8000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0x8000,
                target_offset: 0x10000,
                len: 0x8000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
        ],
    },
    RomFileSpec {
        name: "s92_18.11c",
        len: 0x20000,
        crc32: 0x7f16_2009,
        sha1: Some("346bf42992b4c36c593e21901e22c87ae4a7d86d"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "s92_19.12c",
        len: 0x20000,
        crc32: 0xbead_e53f,
        sha1: Some("277c397dc12752719ec6b47d2224750bd1c07f79"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0x20000,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
];

/// Street Fighter II': Champion Edition (World 920313): MAME `sf2ceea`, clone of `sf2ce` on the same board (program ROMs only).
pub const SF2CEEA_LAYOUT: CpsLayout = CpsLayout {
    id: "sf2ceea",
    title: "Street Fighter II': Champion Edition (World 920313)",
    parent: Some("sf2ce"),
    board: "CPS-B-21/S9263B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: SF2CEEA_FILES,
};

/// MAME `sf2ceua` (`ROM_START( sf2ceua )`): parent files with the clone program ROMs
/// s92u_23a.8f, s92_22a.7f.
const SF2CEUA_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "s92u_23a.8f",
        0xac44_415b,
        "218f8b1886eb72b8547127042b5ae47600e18944",
        0x000000
    ),
    load16_word_swapped!(
        "s92_22a.7f",
        0x99f1_cca4,
        "64111eba81d743fc3fd51d7a89cd0b2eefcc900d",
        0x080000
    ),
    load16_word_swapped!(
        "s92_21a.6f",
        0x925a_7877,
        "1960dca35f0ca6f2b399a9fccfbc0132ac6425d1",
        0x100000
    ),
    load64_word!(
        "s92-1m.3a",
        0x03b0_d852,
        "f370f25c96ad2b94f8c53d6b7139100285a25bef",
        0x000000
    ),
    load64_word!(
        "s92-3m.5a",
        0x8402_89ec,
        "2fb42a242f60ba7e74009b5a90eb26e035ba1e82",
        0x000002
    ),
    load64_word!(
        "s92-2m.4a",
        0xcdb5_f027,
        "4c7d944fef200fdfcaf57758b901b5511188ed2e",
        0x000004
    ),
    load64_word!(
        "s92-4m.6a",
        0xe279_9472,
        "27d3796429338d82a8de246a0ea06dd487a87768",
        0x000006
    ),
    load64_word!(
        "s92-5m.7a",
        0xba8a_2761,
        "4b696d66c51611e43522bed752654314e76d33b6",
        0x200000
    ),
    load64_word!(
        "s92-7m.9a",
        0xe584_bfb5,
        "ebdf1f5e2638eed3a65dda82b1ed9151a355f4c9",
        0x200002
    ),
    load64_word!(
        "s92-6m.8a",
        0x21e3_f87d,
        "4a4961bb68c3a1ce15f9d393d9c03ecb2466cc29",
        0x200004
    ),
    load64_word!(
        "s92-8m.10a",
        0xbefc_47df,
        "520390420da3a0271ba90b0a933e65143265e5cf",
        0x200006
    ),
    load64_word!(
        "s92-10m.3c",
        0x9606_87d5,
        "2868c31121b1c7564e9767b9a19cdbf655c7ed1d",
        0x400000
    ),
    load64_word!(
        "s92-12m.5c",
        0x978e_cd18,
        "648a59706b93c84b4206a968ecbdc3e834c476f6",
        0x400002
    ),
    load64_word!(
        "s92-11m.4c",
        0xd6ec_9a0a,
        "ed6143f8737013b6ef1684e37c05e037e7a80dae",
        0x400004
    ),
    load64_word!(
        "s92-13m.6c",
        0xed2c_67f6,
        "0083c0ffaf6fe7659ff0cf822be4346cd6e61329",
        0x400006
    ),
    RomFileSpec {
        name: "s92_09.11a",
        len: 0x10000,
        crc32: 0x08f6_b60e,
        sha1: Some("8258fcaca4ac419312531eec67079b97f471179c"),
        loads: &[
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0,
                target_offset: 0,
                len: 0x8000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0x8000,
                target_offset: 0x10000,
                len: 0x8000,
                group: 1,
                stride: 1,
                reverse_group: false,
            },
        ],
    },
    RomFileSpec {
        name: "s92_18.11c",
        len: 0x20000,
        crc32: 0x7f16_2009,
        sha1: Some("346bf42992b4c36c593e21901e22c87ae4a7d86d"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "s92_19.12c",
        len: 0x20000,
        crc32: 0xbead_e53f,
        sha1: Some("277c397dc12752719ec6b47d2224750bd1c07f79"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0,
            target_offset: 0x20000,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
];

/// Street Fighter II': Champion Edition (USA 920313): MAME `sf2ceua`, clone of `sf2ce` on the same board (program ROMs only).
pub const SF2CEUA_LAYOUT: CpsLayout = CpsLayout {
    id: "sf2ceua",
    title: "Street Fighter II': Champion Edition (USA 920313)",
    parent: Some("sf2ce"),
    board: "CPS-B-21/S9263B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: SF2CEUA_FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sf2ce_manifest_declares_12mhz_dash_board_and_b21_default_multiplier() {
        let layout = SF2CE_LAYOUT;
        assert_eq!(layout.id, "sf2ce");
        assert_eq!(layout.member_scope, CpsArchiveMemberScope::RootExact);
        assert_eq!(layout.runtime_profile.clocks.main_cpu_hz, 12_000_000);
        assert_eq!(layout.runtime_profile.input.action_buttons_per_player(), 6);
        assert_eq!(
            layout.runtime_profile.video,
            CpsVideoProfile::CpsB21DefS9263B
        );
        assert!(layout.runtime_profile.is_supported_by_current_core());
        assert_eq!(layout.files.len(), 18);
        assert!(layout.files.iter().all(|file| file.sha1.is_some()));
    }

    #[test]
    fn merged_sf2ce_archive_is_detected_by_root_members() {
        let mut names: Vec<String> = SF2CE_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        names.push("sf2red/sf2red.21".to_owned());
        names.push("s92u_23b.8f".to_owned());
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("sf2ce")
        );
    }
}
