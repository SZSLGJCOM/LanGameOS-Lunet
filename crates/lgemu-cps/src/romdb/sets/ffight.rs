use super::super::{
    CPS1_STANDARD_CLOCK_PROFILE, CPS1_TWO_PLAYER_THREE_BUTTON_INPUT, CpsArchiveMemberScope,
    CpsAudioBoardProfile, CpsDisplayRotation, CpsEepromProfile, CpsLayout,
    CpsOptionalPeripheralProfile, CpsProtectionProfile, CpsRuntimeProfile, CpsVideoProfile,
    LoadSpan, RegionSpec, RomFileSpec, RomRegion,
};

const PROGRAM_REGION_LEN: usize = 0x100000;
const GFX_REGION_LEN: usize = 0x200000;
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

/// Graphics, audio CPU and OKI ROMs shared by every registered Final Fight set.
macro_rules! ffight_files {
    ($($program:expr),+ $(,)?) => {
        &[
            $($program,)+
            load64_word!(
                "ff-5m.7a",
                0x9c28_4108,
                "7868f5801347340867720255f8380548ad1a65a7",
                0x000000
            ),
            load64_word!(
                "ff-7m.9a",
                0xa758_4dfb,
                "f7b00a3ca8cb85264ab293089f9f540a8292b49c",
                0x000002
            ),
            load64_word!(
                "ff-1m.3a",
                0x0b60_5e44,
                "5ce16af72858a57aefbf6efed820c2c51935882a",
                0x000004
            ),
            load64_word!(
                "ff-3m.5a",
                0x5229_1cd2,
                "df5f3d3aa96a7a33ff22f2a31382942c4c4f1111",
                0x000006
            ),
            RomFileSpec {
                name: "ff_09.12b",
                len: 0x10000,
                crc32: 0xb836_7eb5,
                sha1: Some("ec3db29fdd6200e9a8f4f8073a7e34aef731354f"),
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
                name: "ff_18.11c",
                len: 0x20000,
                crc32: 0x375c_66e7,
                sha1: Some("36189e23209ce4ae5d9cbabd1574540d0591e7b3"),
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
                name: "ff_19.12c",
                len: 0x20000,
                crc32: 0x1ef1_37f9,
                sha1: Some("974b5e72aa28b87ebfa7438efbdfeda769dedf5e"),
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

const FILES: &[RomFileSpec] = ffight_files![
    load16_byte!(
        "ffe_30.11f",
        0x2347_bf51,
        "de05b347a8b4df4889d4e594e1abf741afdf0ab4",
        0x000000
    ),
    load16_byte!(
        "ffe_35.11h",
        0x5f69_4ecc,
        "57c45ffcada0cdaf1f97c7e33c8300539828a238",
        0x000001
    ),
    load16_byte!(
        "ffe_31.12f",
        0x6dc6_b792,
        "553abebed2a1fa1ee2d85a4117f40d90e2321cea",
        0x040000
    ),
    load16_byte!(
        "ffe_36.12h",
        0xb36a_0b99,
        "cfb27987ee3d54c83c6fb73437a79dcdd96df22f",
        0x040001
    ),
    load16_word_swapped!(
        "ff-32m.8h",
        0xc747_696e,
        "d3362dadded31ccb7eaf71ef282d698d18edd722",
        0x080000
    ),
];

/// MAME `ffightu` program lanes (`ROM_START( ffightu )`).
const FFIGHTU_FILES: &[RomFileSpec] = ffight_files![
    load16_byte!(
        "ff_36.11f",
        0xf9a5_ce83,
        "0756ae576a1f6d5b8b22f8630dca40ef38567ea6",
        0x000000
    ),
    load16_byte!(
        "ff_42.11h",
        0x65f1_1215,
        "5045a467f3e228c02b4a355b52f58263ffa90113",
        0x000001
    ),
    load16_byte!(
        "ff_37.12f",
        0xe103_3784,
        "38f44434c8befd623953ae23d6e5ff4e201d6627",
        0x040000
    ),
    load16_byte!(
        "ffu_43.12h",
        0x4ca6_5947,
        "74ffe00df96273770a24d9a46f13e53ea8812670",
        0x040001
    ),
    load16_word_swapped!(
        "ff-32m.8h",
        0xc747_696e,
        "d3362dadded31ccb7eaf71ef282d698d18edd722",
        0x080000
    ),
];

const RUNTIME_PROFILE: CpsRuntimeProfile = CpsRuntimeProfile {
    clocks: CPS1_STANDARD_CLOCK_PROFILE,
    input: CPS1_TWO_PLAYER_THREE_BUTTON_INPUT,
    audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
    eeprom: CpsEepromProfile::NotPresent,
    protection: CpsProtectionProfile::CpsB04IdentityOnly,
    optional_peripherals: CpsOptionalPeripheralProfile::None,
    video: CpsVideoProfile::CpsB04S224B,
    display_rotation: CpsDisplayRotation::None,
    dip_switches: [0xff; 3],
};

pub const FFIGHT_LAYOUT: CpsLayout = CpsLayout {
    id: "ffight",
    title: "Final Fight (World, set 2)",
    parent: None,
    board: "CPS-B-04/S224B",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: FILES,
};

/// Final Fight (USA, set 1): MAME `ffightu`, CPS-B-04 / S224B like the parent.
pub const FFIGHTU_LAYOUT: CpsLayout = CpsLayout {
    id: "ffightu",
    title: "Final Fight (USA, set 1)",
    parent: Some("ffight"),
    board: "CPS-B-04/S224B",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: FFIGHTU_FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_manifest_declares_the_b04_s224b_board_and_three_button_cabinet() {
        let layout = FFIGHT_LAYOUT;
        assert_eq!(layout.id, "ffight");
        assert_eq!(layout.title, "Final Fight (World, set 2)");
        assert_eq!(layout.board, "CPS-B-04/S224B");
        assert_eq!(layout.member_scope, CpsArchiveMemberScope::UniqueBasename);
        assert_eq!(layout.runtime_profile.clocks, CPS1_STANDARD_CLOCK_PROFILE);
        assert_eq!(
            layout.runtime_profile.input,
            CPS1_TWO_PLAYER_THREE_BUTTON_INPUT
        );
        assert_eq!(layout.runtime_profile.input.action_buttons_per_player(), 3);
        assert_eq!(
            layout.runtime_profile.protection,
            CpsProtectionProfile::CpsB04IdentityOnly
        );
        assert_eq!(layout.runtime_profile.video, CpsVideoProfile::CpsB04S224B);
        assert!(layout.runtime_profile.is_supported_by_current_core());
    }

    #[test]
    fn parent_manifest_preserves_byte_program_lanes_and_word_gfx_lanes() {
        let layout = FFIGHT_LAYOUT;
        assert_eq!(layout.region(RomRegion::Program).unwrap().len, 0x100000);
        assert_eq!(layout.region(RomRegion::Gfx).unwrap().len, 0x200000);
        assert_eq!(layout.region(RomRegion::AudioCpu).unwrap().len, 0x18000);
        assert_eq!(layout.region(RomRegion::Oki).unwrap().len, 0x40000);
        assert_eq!(layout.files.len(), 12);
        assert_eq!(layout.files[0].loads[0].target_offset, 0x000000);
        assert_eq!(layout.files[1].loads[0].target_offset, 0x000001);
        assert_eq!(layout.files[5].loads[0].target_offset, 0x000000);
        assert_eq!(layout.files[8].loads[0].target_offset, 0x000006);
    }

    #[test]
    fn ffightu_clone_swaps_only_the_mame_us_program_lanes() {
        let clone = FFIGHTU_LAYOUT;
        assert_eq!(clone.id, "ffightu");
        assert_eq!(clone.title, "Final Fight (USA, set 1)");
        assert_eq!(clone.parent, Some("ffight"));
        assert_eq!(clone.board, FFIGHT_LAYOUT.board);
        assert_eq!(clone.member_scope, CpsArchiveMemberScope::UniqueBasename);
        assert_eq!(clone.runtime_profile, FFIGHT_LAYOUT.runtime_profile);
        assert_eq!(clone.regions, FFIGHT_LAYOUT.regions);
        assert!(clone.runtime_profile.is_supported_by_current_core());
        assert_eq!(clone.files.len(), 12);
        let program: Vec<_> = clone.files[..5]
            .iter()
            .map(|file| (file.name, file.crc32, file.loads[0].target_offset))
            .collect();
        assert_eq!(
            program,
            [
                ("ff_36.11f", 0xf9a5_ce83, 0x000000),
                ("ff_42.11h", 0x65f1_1215, 0x000001),
                ("ff_37.12f", 0xe103_3784, 0x040000),
                ("ffu_43.12h", 0x4ca6_5947, 0x040001),
                ("ff-32m.8h", 0xc747_696e, 0x080000),
            ]
        );
        // Graphics, audio CPU and OKI ROMs are the parent's (MAME ffightu ROM_START).
        assert_eq!(clone.files[5..], FFIGHT_LAYOUT.files[5..]);
    }
}
