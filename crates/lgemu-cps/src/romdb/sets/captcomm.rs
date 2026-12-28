use super::super::{
    CPS1_FOUR_PLAYER_TWO_BUTTON_INPUT, CPS1_STANDARD_CLOCK_PROFILE, CpsArchiveMemberScope,
    CpsAudioBoardProfile, CpsDisplayRotation, CpsEepromProfile, CpsLayout,
    CpsOptionalPeripheralProfile, CpsProtectionProfile, CpsRuntimeProfile, CpsVideoProfile,
    LoadSpan, RegionSpec, RomFileSpec, RomRegion,
};

const PROGRAM_REGION_LEN: usize = 0x200000;
const GFX_REGION_LEN: usize = 0x400000;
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

macro_rules! load16_byte {
    ($name:literal, $crc:literal, $sha1:literal, $target:literal) => {
        RomFileSpec {
            name: $name,
            len: 0x20000,
            crc32: $crc,
            sha1: Some($sha1),
            loads: &[LoadSpan {
                region: RomRegion::Program,
                source_offset: 0,
                target_offset: $target,
                len: 0x20000,
                group: 1,
                stride: 2,
                reverse_group: false,
            }],
        }
    };
}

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
        "cce_23f.8f",
        0x42c8_14c5,
        "60e6ae6b8a89cdaa1abf1749c60a5e3b3972e1ab",
        0x000000
    ),
    load16_word_swapped!(
        "cc_22f.7f",
        0x0fd3_4195,
        "fb2b9a53af43507f13c4f94eaebbf0b538b2e754",
        0x080000
    ),
    load16_byte!(
        "cc_24f.9e",
        0x3a79_4f25,
        "7f3722a4ef0c1d7acb73e6bac9dd6ae7b35e6374",
        0x100000
    ),
    load16_byte!(
        "cc_28f.9f",
        0xfc3c_2906,
        "621c3b79b6fdea1665bb316eb539e5916e890656",
        0x100001
    ),
    load64_word!(
        "cc-5m.3a",
        0x7261_d8ba,
        "4b66292e42d20d0b79a756f0e445492ddb9c6bbc",
        0x000000
    ),
    load64_word!(
        "cc-7m.5a",
        0x6a60_f949,
        "87391ff92abaf3e451f70d789a938cffbd1fd222",
        0x000002
    ),
    load64_word!(
        "cc-1m.4a",
        0x0063_7302,
        "2c554b59cceec2de67a9a4bc6281fe846d3c8cd2",
        0x000004
    ),
    load64_word!(
        "cc-3m.6a",
        0xcc87_cf61,
        "7fb1f49494cc1a08aded20754bb0cefb1c323198",
        0x000006
    ),
    load64_word!(
        "cc-6m.7a",
        0x2871_8bed,
        "dfdc4dd14dc609783bad94d608a9e9b137dea944",
        0x200000
    ),
    load64_word!(
        "cc-8m.9a",
        0xd4ac_c53a,
        "d03282ebbde362e679cc97f772aa9baf163d7606",
        0x200002
    ),
    load64_word!(
        "cc-2m.8a",
        0x0c69_f151,
        "a170b8e568439e4a26d84376d53560e4248e4e2f",
        0x200004
    ),
    load64_word!(
        "cc-4m.10a",
        0x1f9e_bb97,
        "023d00cb7b6a52d1b29e2052abe08ef34cb0c55c",
        0x200006
    ),
    RomFileSpec {
        name: "cc_09.11a",
        len: 0x10000,
        crc32: 0x698e_8b58,
        sha1: Some("b7a3d905a7ed2c430426ca2e185e3d7e75e752a1"),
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
        name: "cc_18.11c",
        len: 0x20000,
        crc32: 0x6de2_c2db,
        sha1: Some("9a1eaba8d104f59a5e61f89679bb5de0c0c64364"),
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
        name: "cc_19.12c",
        len: 0x20000,
        crc32: 0xb990_91ae,
        sha1: Some("b19197c7ad3aeaf5f41c26bf853b0c9b502ecfca"),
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
    clocks: CPS1_STANDARD_CLOCK_PROFILE,
    input: CPS1_FOUR_PLAYER_TWO_BUTTON_INPUT,
    audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
    eeprom: CpsEepromProfile::NotPresent,
    // Research recognition only: four-player cabinets are outside the product input adapter.
    protection: CpsProtectionProfile::CpsB21Bt3IdentityOnly,
    optional_peripherals: CpsOptionalPeripheralProfile::None,
    video: CpsVideoProfile::CpsB21Bt3Cc63B,
    display_rotation: CpsDisplayRotation::None,
    dip_switches: [0xff; 3],
};

/// Captain Commando (World 911202). Recognition-only until multiport input ships.
pub const CAPTCOMM_LAYOUT: CpsLayout = CpsLayout {
    id: "captcomm",
    title: "Captain Commando (World 911202)",
    parent: None,
    board: "CPS-B-21/CC63B",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: FILES,
};

/// MAME `captcommjr1` (`ROM_START( captcommjr1 )`): parent files with the clone program ROMs
/// ccj_23b.8f, ccj_22c.7f, ccj_24b.9e, ccj_28b.9f.
const CAPTCOMMJR1_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "ccj_23b.8f",
        0xe2a2_d80e,
        "ec3c455974b77cd2e4357546aea4cb25690a041f",
        0x000000
    ),
    load16_word_swapped!(
        "ccj_22c.7f",
        0x9b82_a052,
        "8247fe45fea8c47072a66d6707202bcdb8c62923",
        0x080000
    ),
    load16_byte!(
        "ccj_24b.9e",
        0x84ff_99b2,
        "5b02c91f3d0f8fb46db9596136b683f5a22dc15f",
        0x100000
    ),
    load16_byte!(
        "ccj_28b.9f",
        0xfbce_c223,
        "daf484baece5b3a11f3dcabb758b8bdd736a1fb6",
        0x100001
    ),
    load64_word!(
        "cc-5m.3a",
        0x7261_d8ba,
        "4b66292e42d20d0b79a756f0e445492ddb9c6bbc",
        0x000000
    ),
    load64_word!(
        "cc-7m.5a",
        0x6a60_f949,
        "87391ff92abaf3e451f70d789a938cffbd1fd222",
        0x000002
    ),
    load64_word!(
        "cc-1m.4a",
        0x0063_7302,
        "2c554b59cceec2de67a9a4bc6281fe846d3c8cd2",
        0x000004
    ),
    load64_word!(
        "cc-3m.6a",
        0xcc87_cf61,
        "7fb1f49494cc1a08aded20754bb0cefb1c323198",
        0x000006
    ),
    load64_word!(
        "cc-6m.7a",
        0x2871_8bed,
        "dfdc4dd14dc609783bad94d608a9e9b137dea944",
        0x200000
    ),
    load64_word!(
        "cc-8m.9a",
        0xd4ac_c53a,
        "d03282ebbde362e679cc97f772aa9baf163d7606",
        0x200002
    ),
    load64_word!(
        "cc-2m.8a",
        0x0c69_f151,
        "a170b8e568439e4a26d84376d53560e4248e4e2f",
        0x200004
    ),
    load64_word!(
        "cc-4m.10a",
        0x1f9e_bb97,
        "023d00cb7b6a52d1b29e2052abe08ef34cb0c55c",
        0x200006
    ),
    RomFileSpec {
        name: "cc_09.11a",
        len: 0x10000,
        crc32: 0x698e_8b58,
        sha1: Some("b7a3d905a7ed2c430426ca2e185e3d7e75e752a1"),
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
        name: "cc_18.11c",
        len: 0x20000,
        crc32: 0x6de2_c2db,
        sha1: Some("9a1eaba8d104f59a5e61f89679bb5de0c0c64364"),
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
        name: "cc_19.12c",
        len: 0x20000,
        crc32: 0xb990_91ae,
        sha1: Some("b19197c7ad3aeaf5f41c26bf853b0c9b502ecfca"),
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

/// Captain Commando (Japan 910928): MAME `captcommjr1`, clone of `captcomm` on the same board (program ROMs only).
pub const CAPTCOMMJR1_LAYOUT: CpsLayout = CpsLayout {
    id: "captcommjr1",
    title: "Captain Commando (Japan 910928)",
    parent: Some("captcomm"),
    board: "CPS-B-21/CC63B",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: CAPTCOMMJR1_FILES,
};

/// MAME `captcommr1` (`ROM_START( captcommr1 )`): parent files with the clone program ROMs
/// cce_23d.8f, cc_22d.7f, cc_24d.9e, cc_28d.9f.
const CAPTCOMMR1_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "cce_23d.8f",
        0x19c5_8ece,
        "6e23e87db29b2c5698b7cead99d1106a2e190648",
        0x000000
    ),
    load16_word_swapped!(
        "cc_22d.7f",
        0xa919_49b7,
        "c027af89cd8f6bd3aaed61114582322c42e0c74f",
        0x080000
    ),
    load16_byte!(
        "cc_24d.9e",
        0x680e_543f,
        "cfa963ab6329f615807db213bf53841860ed3149",
        0x100000
    ),
    load16_byte!(
        "cc_28d.9f",
        0x8820_039f,
        "d68ce0b34ade75b8c5214168b2b1e0cdff45cd52",
        0x100001
    ),
    load64_word!(
        "cc-5m.3a",
        0x7261_d8ba,
        "4b66292e42d20d0b79a756f0e445492ddb9c6bbc",
        0x000000
    ),
    load64_word!(
        "cc-7m.5a",
        0x6a60_f949,
        "87391ff92abaf3e451f70d789a938cffbd1fd222",
        0x000002
    ),
    load64_word!(
        "cc-1m.4a",
        0x0063_7302,
        "2c554b59cceec2de67a9a4bc6281fe846d3c8cd2",
        0x000004
    ),
    load64_word!(
        "cc-3m.6a",
        0xcc87_cf61,
        "7fb1f49494cc1a08aded20754bb0cefb1c323198",
        0x000006
    ),
    load64_word!(
        "cc-6m.7a",
        0x2871_8bed,
        "dfdc4dd14dc609783bad94d608a9e9b137dea944",
        0x200000
    ),
    load64_word!(
        "cc-8m.9a",
        0xd4ac_c53a,
        "d03282ebbde362e679cc97f772aa9baf163d7606",
        0x200002
    ),
    load64_word!(
        "cc-2m.8a",
        0x0c69_f151,
        "a170b8e568439e4a26d84376d53560e4248e4e2f",
        0x200004
    ),
    load64_word!(
        "cc-4m.10a",
        0x1f9e_bb97,
        "023d00cb7b6a52d1b29e2052abe08ef34cb0c55c",
        0x200006
    ),
    RomFileSpec {
        name: "cc_09.11a",
        len: 0x10000,
        crc32: 0x698e_8b58,
        sha1: Some("b7a3d905a7ed2c430426ca2e185e3d7e75e752a1"),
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
        name: "cc_18.11c",
        len: 0x20000,
        crc32: 0x6de2_c2db,
        sha1: Some("9a1eaba8d104f59a5e61f89679bb5de0c0c64364"),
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
        name: "cc_19.12c",
        len: 0x20000,
        crc32: 0xb990_91ae,
        sha1: Some("b19197c7ad3aeaf5f41c26bf853b0c9b502ecfca"),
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

/// Captain Commando (World 911014): MAME `captcommr1`, clone of `captcomm` on the same board (program ROMs only).
pub const CAPTCOMMR1_LAYOUT: CpsLayout = CpsLayout {
    id: "captcommr1",
    title: "Captain Commando (World 911014)",
    parent: Some("captcomm"),
    board: "CPS-B-21/CC63B",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: CAPTCOMMR1_FILES,
};

/// MAME `captcommj` (`ROM_START( captcommj )`): parent files with the clone program ROMs
/// ccj_23f.8f.
const CAPTCOMMJ_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "ccj_23f.8f",
        0x5b48_2b62,
        "c871aa1eb9ecc117c3079995d1f5212193bd2e12",
        0x000000
    ),
    load16_word_swapped!(
        "cc_22f.7f",
        0x0fd3_4195,
        "fb2b9a53af43507f13c4f94eaebbf0b538b2e754",
        0x080000
    ),
    load16_byte!(
        "cc_24f.9e",
        0x3a79_4f25,
        "7f3722a4ef0c1d7acb73e6bac9dd6ae7b35e6374",
        0x100000
    ),
    load16_byte!(
        "cc_28f.9f",
        0xfc3c_2906,
        "621c3b79b6fdea1665bb316eb539e5916e890656",
        0x100001
    ),
    load64_word!(
        "cc-5m.3a",
        0x7261_d8ba,
        "4b66292e42d20d0b79a756f0e445492ddb9c6bbc",
        0x000000
    ),
    load64_word!(
        "cc-7m.5a",
        0x6a60_f949,
        "87391ff92abaf3e451f70d789a938cffbd1fd222",
        0x000002
    ),
    load64_word!(
        "cc-1m.4a",
        0x0063_7302,
        "2c554b59cceec2de67a9a4bc6281fe846d3c8cd2",
        0x000004
    ),
    load64_word!(
        "cc-3m.6a",
        0xcc87_cf61,
        "7fb1f49494cc1a08aded20754bb0cefb1c323198",
        0x000006
    ),
    load64_word!(
        "cc-6m.7a",
        0x2871_8bed,
        "dfdc4dd14dc609783bad94d608a9e9b137dea944",
        0x200000
    ),
    load64_word!(
        "cc-8m.9a",
        0xd4ac_c53a,
        "d03282ebbde362e679cc97f772aa9baf163d7606",
        0x200002
    ),
    load64_word!(
        "cc-2m.8a",
        0x0c69_f151,
        "a170b8e568439e4a26d84376d53560e4248e4e2f",
        0x200004
    ),
    load64_word!(
        "cc-4m.10a",
        0x1f9e_bb97,
        "023d00cb7b6a52d1b29e2052abe08ef34cb0c55c",
        0x200006
    ),
    RomFileSpec {
        name: "cc_09.11a",
        len: 0x10000,
        crc32: 0x698e_8b58,
        sha1: Some("b7a3d905a7ed2c430426ca2e185e3d7e75e752a1"),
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
        name: "cc_18.11c",
        len: 0x20000,
        crc32: 0x6de2_c2db,
        sha1: Some("9a1eaba8d104f59a5e61f89679bb5de0c0c64364"),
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
        name: "cc_19.12c",
        len: 0x20000,
        crc32: 0xb990_91ae,
        sha1: Some("b19197c7ad3aeaf5f41c26bf853b0c9b502ecfca"),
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

/// Captain Commando (Japan 911202): MAME `captcommj`, clone of `captcomm` on the same board (program ROMs only).
pub const CAPTCOMMJ_LAYOUT: CpsLayout = CpsLayout {
    id: "captcommj",
    title: "Captain Commando (Japan 911202)",
    parent: Some("captcomm"),
    board: "CPS-B-21/CC63B",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: CAPTCOMMJ_FILES,
};

/// MAME `captcommu` (`ROM_START( captcommu )`): parent files with the clone program ROMs
/// ccu_23b.8f, ccu_22c.7f, ccu_24b.9e, ccu_28b.9f.
const CAPTCOMMU_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "ccu_23b.8f",
        0x03da_44fd,
        "0bf382933b4b44082bbaf63e96acd83ab8808a34",
        0x000000
    ),
    load16_word_swapped!(
        "ccu_22c.7f",
        0x9b82_a052,
        "8247fe45fea8c47072a66d6707202bcdb8c62923",
        0x080000
    ),
    load16_byte!(
        "ccu_24b.9e",
        0x84ff_99b2,
        "5b02c91f3d0f8fb46db9596136b683f5a22dc15f",
        0x100000
    ),
    load16_byte!(
        "ccu_28b.9f",
        0xfbce_c223,
        "daf484baece5b3a11f3dcabb758b8bdd736a1fb6",
        0x100001
    ),
    load64_word!(
        "cc-5m.3a",
        0x7261_d8ba,
        "4b66292e42d20d0b79a756f0e445492ddb9c6bbc",
        0x000000
    ),
    load64_word!(
        "cc-7m.5a",
        0x6a60_f949,
        "87391ff92abaf3e451f70d789a938cffbd1fd222",
        0x000002
    ),
    load64_word!(
        "cc-1m.4a",
        0x0063_7302,
        "2c554b59cceec2de67a9a4bc6281fe846d3c8cd2",
        0x000004
    ),
    load64_word!(
        "cc-3m.6a",
        0xcc87_cf61,
        "7fb1f49494cc1a08aded20754bb0cefb1c323198",
        0x000006
    ),
    load64_word!(
        "cc-6m.7a",
        0x2871_8bed,
        "dfdc4dd14dc609783bad94d608a9e9b137dea944",
        0x200000
    ),
    load64_word!(
        "cc-8m.9a",
        0xd4ac_c53a,
        "d03282ebbde362e679cc97f772aa9baf163d7606",
        0x200002
    ),
    load64_word!(
        "cc-2m.8a",
        0x0c69_f151,
        "a170b8e568439e4a26d84376d53560e4248e4e2f",
        0x200004
    ),
    load64_word!(
        "cc-4m.10a",
        0x1f9e_bb97,
        "023d00cb7b6a52d1b29e2052abe08ef34cb0c55c",
        0x200006
    ),
    RomFileSpec {
        name: "cc_09.11a",
        len: 0x10000,
        crc32: 0x698e_8b58,
        sha1: Some("b7a3d905a7ed2c430426ca2e185e3d7e75e752a1"),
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
        name: "cc_18.11c",
        len: 0x20000,
        crc32: 0x6de2_c2db,
        sha1: Some("9a1eaba8d104f59a5e61f89679bb5de0c0c64364"),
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
        name: "cc_19.12c",
        len: 0x20000,
        crc32: 0xb990_91ae,
        sha1: Some("b19197c7ad3aeaf5f41c26bf853b0c9b502ecfca"),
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

/// Captain Commando (USA 910928): MAME `captcommu`, clone of `captcomm` on the same board (program ROMs only).
pub const CAPTCOMMU_LAYOUT: CpsLayout = CpsLayout {
    id: "captcommu",
    title: "Captain Commando (USA 910928)",
    parent: Some("captcomm"),
    board: "CPS-B-21/CC63B",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: CAPTCOMMU_FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_manifest_declares_research_cc63b_board_and_four_player_cabinet() {
        let layout = CAPTCOMM_LAYOUT;
        assert_eq!(layout.id, "captcomm");
        assert_eq!(layout.board, "CPS-B-21/CC63B");
        assert_eq!(layout.member_scope, CpsArchiveMemberScope::UniqueBasename);
        assert_eq!(
            layout.runtime_profile.input,
            CPS1_FOUR_PLAYER_TWO_BUTTON_INPUT
        );
        assert_eq!(
            layout.runtime_profile.video,
            CpsVideoProfile::CpsB21Bt3Cc63B
        );
        assert_eq!(
            layout.runtime_profile.protection,
            CpsProtectionProfile::CpsB21Bt3IdentityOnly
        );
        assert!(layout.runtime_profile.is_supported_by_current_core());
    }

    #[test]
    fn parent_manifest_covers_extended_program_and_both_graphics_banks() {
        let layout = CAPTCOMM_LAYOUT;
        assert_eq!(layout.region(RomRegion::Program).unwrap().len, 0x200000);
        assert_eq!(layout.region(RomRegion::Gfx).unwrap().len, 0x400000);
        assert_eq!(layout.files.len(), 15);
        assert_eq!(layout.files[2].loads[0].target_offset, 0x100000);
        assert_eq!(layout.files[3].loads[0].target_offset, 0x100001);
        assert_eq!(layout.files[8].loads[0].target_offset, 0x200000);
    }
}
