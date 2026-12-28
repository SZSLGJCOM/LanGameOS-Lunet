use super::super::{
    CPS1_STANDARD_CLOCK_PROFILE, CPS1_TWO_PLAYER_SIX_BUTTON_INPUT, CpsArchiveMemberScope,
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

macro_rules! sf2_files {
    ($($program:expr),+ $(,)?) => {
        &[
        $($program,)+
        load64_word!("sf2-5m.4a", 0x22c9_cc8e, "b9194fb337b30502c1c9501cd6c64ae4035544d4", 0x000000),
        load64_word!("sf2-7m.6a", 0x5721_3be8, "3759b851ac0904ec79cbb67a2264d384b6f2f9f9", 0x000002),
        load64_word!("sf2-1m.3a", 0xba52_9b4f, "520840d727161cf09ca784919fa37bc9b54cc3ce", 0x000004),
        load64_word!("sf2-3m.5a", 0x4b1b_33a8, "2360cff890551f76775739e2d6563858bff80e41", 0x000006),
        load64_word!("sf2-6m.4c", 0x2c7e_2229, "357c2275af9133fd0bd6fbb1fa9ad5e0b490b3a2", 0x200000),
        load64_word!("sf2-8m.6c", 0xb554_8f17, "baa92b91cf616bc9e2a8a66adc777ffbf962a51b", 0x200002),
        load64_word!("sf2-2m.3c", 0x14b8_4312, "2eea16673e60ba7a10bd4d8f6c217bb2441a5b0e", 0x200004),
        load64_word!("sf2-4m.5c", 0x5e9c_d89a, "f787aab98668d4c2c54fc4ba677c0cb808e4f31e", 0x200006),
        load64_word!("sf2-13m.4d", 0x994b_fa58, "5669b845f624b10e7be56bfc89b76592258ce48b", 0x400000),
        load64_word!("sf2-15m.6d", 0x3e66_ad9d, "9af9df0826988872662753e9717c48d46f2974b0", 0x400002),
        load64_word!("sf2-9m.3d", 0xc1be_faa8, "a6a7f4725e52678cbd8d557285c01cdccb2c2602", 0x400004),
        load64_word!("sf2-11m.5d", 0x0627_c831, "f9a92d614e8877d648449de2612fc8b43c85e4c2", 0x400006),
        RomFileSpec {
            name: "sf2_9.12a",
            len: 0x10000,
            crc32: 0xa482_3a1b,
            sha1: Some("7b6bf59dfd578bfbbdb64c27988796783442d659"),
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
            name: "sf2_18.11c",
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
            name: "sf2_19.12c",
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
        ]
    };
}

const SF2_FILES: &[RomFileSpec] = sf2_files![
    load16_byte!(
        "sf2e_30g.11e",
        0xfe39_ee33,
        "22558eb15e035b09b80935a32b8425d91cd79669",
        0x000000
    ),
    load16_byte!(
        "sf2e_37g.11f",
        0xfb92_cd74,
        "bf1ccfe7cc1133f0f65556430311108722add1f2",
        0x000001
    ),
    load16_byte!(
        "sf2e_31g.12e",
        0x69a0_a301,
        "86a3954335310865b14ce8b4e0e4499feb14fc12",
        0x040000
    ),
    load16_byte!(
        "sf2e_38g.12f",
        0x5e22_db70,
        "6565946591a18eaf46f04c1aa449ee0ae9ac2901",
        0x040001
    ),
    load16_byte!(
        "sf2e_28g.9e",
        0x8bf9_f1e5,
        "bbcef63f35e5bff3f373968ba1278dd6bd86b593",
        0x080000
    ),
    load16_byte!(
        "sf2e_35g.9f",
        0x626e_f934,
        "507bda3e4519de237aca919cf72e543403ec9724",
        0x080001
    ),
    load16_byte!(
        "sf2_29b.10e",
        0xbb4a_f315,
        "75f0827f4f7e9f292add46467f8d4fe19b2514c9",
        0x0c0000
    ),
    load16_byte!(
        "sf2_36b.10f",
        0xc02a_13eb,
        "b807cc495bff3f95d03b061fc629c95f965cb6d8",
        0x0c0001
    ),
];

const SF2UA_FILES: &[RomFileSpec] = sf2_files![
    load16_byte!(
        "sf2u_30a.11e",
        0x08be_b861,
        "d47f16d0d692dc6405df0aecd7d9fc3f9718c0d1",
        0x000000
    ),
    load16_byte!(
        "sf2u_37a.11f",
        0xb763_8d69,
        "b615a2e0e8772462fd875b2e8d2ccba82a8b3c47",
        0x000001
    ),
    load16_byte!(
        "sf2u_31a.12e",
        0x0d53_94e0,
        "e1d88ff3669f1dbe1e3fbdf8aa9e2c63adbbcb48",
        0x040000
    ),
    load16_byte!(
        "sf2u_38a.12f",
        0x42d6_a79e,
        "5f1e2c176d065325883a60767d05b1a542372b6a",
        0x040001
    ),
    load16_byte!(
        "sf2u_28a.9e",
        0x387a_175c,
        "2635bb82758cf217cee63b254a537b02275a6838",
        0x080000
    ),
    load16_byte!(
        "sf2u_35a.9f",
        0xa1a5_adcc,
        "47874e6d403256d828474b29e3d93c92efd9e1ce",
        0x080001
    ),
    load16_byte!(
        "sf2_29b.10e",
        0xbb4a_f315,
        "75f0827f4f7e9f292add46467f8d4fe19b2514c9",
        0x0c0000
    ),
    load16_byte!(
        "sf2_36b.10f",
        0xc02a_13eb,
        "b807cc495bff3f95d03b061fc629c95f965cb6d8",
        0x0c0001
    ),
];

pub const SF2_LAYOUT: CpsLayout = CpsLayout {
    id: "sf2",
    title: "Street Fighter II",
    parent: None,
    board: "90629B-3",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_STANDARD_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_SIX_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::NotPresent,
        protection: CpsProtectionProfile::CpsB11IdentityOnly,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB11Stf29,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xff, 0xfc, 0x9f],
    },
    regions: REGIONS,
    files: SF2_FILES,
};

pub const SF2UA_LAYOUT: CpsLayout = CpsLayout {
    id: "sf2ua",
    title: "Street Fighter II (US)",
    parent: Some("sf2"),
    board: "90629B-2",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_STANDARD_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_SIX_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::NotPresent,
        protection: CpsProtectionProfile::CpsB17IdentityOnly,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB17Stf29,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xff, 0xfc, 0x9f],
    },
    regions: REGIONS,
    files: SF2UA_FILES,
};
