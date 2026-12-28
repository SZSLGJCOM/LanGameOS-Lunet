use super::super::{
    CPS1_STANDARD_CLOCK_PROFILE, CPS1_THREE_PLAYER_TWO_BUTTON_INPUT, CpsArchiveMemberScope,
    CpsAudioBoardProfile, CpsDisplayRotation, CpsEepromProfile, CpsLayout,
    CpsOptionalPeripheralProfile, CpsProtectionProfile, CpsRuntimeProfile, CpsVideoProfile,
    LoadSpan, RegionSpec, RomFileSpec, RomRegion,
};

const PROGRAM_REGION_LEN: usize = 0x100000;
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
        "kr_23e.8f",
        0x1b39_97eb,
        "724b68eff319fcdf0dd3bc1eb6662996c1f6ecd9",
        0x000000
    ),
    load16_word_swapped!(
        "kr_22.7f",
        0xd0b6_71a9,
        "9865472c5fc3f617345e23b5de5a9ba177945b5a",
        0x080000
    ),
    load64_word!(
        "kr-5m.3a",
        0x9e36_c1a4,
        "772daae74e119371dfb76fde9775bda78a8ba125",
        0x000000
    ),
    load64_word!(
        "kr-7m.5a",
        0xc583_2cae,
        "a188cf401cd3a2909b377d3059f14d22ec3b0643",
        0x000002
    ),
    load64_word!(
        "kr-1m.4a",
        0xf095_be2d,
        "0427d1574062f277a9d04440019d5638b05de561",
        0x000004
    ),
    load64_word!(
        "kr-3m.6a",
        0x179d_fd96,
        "b1844e69da7ab13474da569978d5b47deb8eb2be",
        0x000006
    ),
    load64_word!(
        "kr-6m.7a",
        0x1f42_98d2,
        "4b162a7f649b0bcd676f8ca0c5eee9a1250d6452",
        0x200000
    ),
    load64_word!(
        "kr-8m.9a",
        0x37fa_8751,
        "b88b39d1f08621f15a5620095aef998346fa9891",
        0x200002
    ),
    load64_word!(
        "kr-2m.8a",
        0x0200_bc3d,
        "c900b1be2b4e49b951e5c1e3fd1e19d21b82986e",
        0x200004
    ),
    load64_word!(
        "kr-4m.10a",
        0x0bb2_b4e7,
        "983b800925d58e4aeb4e5105f93ed5faf66d009c",
        0x200006
    ),
    RomFileSpec {
        name: "kr_09.11a",
        len: 0x10000,
        crc32: 0x5e44_d9ee,
        sha1: Some("47a7503321be8d52b5c44af838e3bb82ee15a415"),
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
        name: "kr_18.11c",
        len: 0x20000,
        crc32: 0xda69_d15f,
        sha1: Some("9616207e693bae85705f786cef60b9f6951b5067"),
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
        name: "kr_19.12c",
        len: 0x20000,
        crc32: 0xbfc6_54e9,
        sha1: Some("01b3d92e4dedf55ea3933d387c7ddb9ba2549773"),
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
    input: CPS1_THREE_PLAYER_TWO_BUTTON_INPUT,
    audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
    eeprom: CpsEepromProfile::NotPresent,
    // Research recognition only: three-player cabinets are outside the product input adapter.
    protection: CpsProtectionProfile::CpsB21Bt4IdentityOnly,
    optional_peripherals: CpsOptionalPeripheralProfile::None,
    video: CpsVideoProfile::CpsB21Bt4Kr63B,
    display_rotation: CpsDisplayRotation::None,
    dip_switches: [0xff; 3],
};

/// Knights of the Round (World 911127). Recognition-only until multiport input ships.
pub const KNIGHTS_LAYOUT: CpsLayout = CpsLayout {
    id: "knights",
    title: "Knights of the Round (World 911127)",
    parent: None,
    board: "CPS-B-21/KR63B",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: FILES,
};

/// MAME `knightsj` (`ROM_START( knightsj )`): parent files with the clone program ROMs
/// kr_23j.8f.
const KNIGHTSJ_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "kr_23j.8f",
        0xeae7_417f,
        "2ec808265a9a231922e2397d7e8f3c3841a90859",
        0x000000
    ),
    load16_word_swapped!(
        "kr_22.7f",
        0xd0b6_71a9,
        "9865472c5fc3f617345e23b5de5a9ba177945b5a",
        0x080000
    ),
    load64_word!(
        "kr-5m.3a",
        0x9e36_c1a4,
        "772daae74e119371dfb76fde9775bda78a8ba125",
        0x000000
    ),
    load64_word!(
        "kr-7m.5a",
        0xc583_2cae,
        "a188cf401cd3a2909b377d3059f14d22ec3b0643",
        0x000002
    ),
    load64_word!(
        "kr-1m.4a",
        0xf095_be2d,
        "0427d1574062f277a9d04440019d5638b05de561",
        0x000004
    ),
    load64_word!(
        "kr-3m.6a",
        0x179d_fd96,
        "b1844e69da7ab13474da569978d5b47deb8eb2be",
        0x000006
    ),
    load64_word!(
        "kr-6m.7a",
        0x1f42_98d2,
        "4b162a7f649b0bcd676f8ca0c5eee9a1250d6452",
        0x200000
    ),
    load64_word!(
        "kr-8m.9a",
        0x37fa_8751,
        "b88b39d1f08621f15a5620095aef998346fa9891",
        0x200002
    ),
    load64_word!(
        "kr-2m.8a",
        0x0200_bc3d,
        "c900b1be2b4e49b951e5c1e3fd1e19d21b82986e",
        0x200004
    ),
    load64_word!(
        "kr-4m.10a",
        0x0bb2_b4e7,
        "983b800925d58e4aeb4e5105f93ed5faf66d009c",
        0x200006
    ),
    RomFileSpec {
        name: "kr_09.11a",
        len: 0x10000,
        crc32: 0x5e44_d9ee,
        sha1: Some("47a7503321be8d52b5c44af838e3bb82ee15a415"),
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
        name: "kr_18.11c",
        len: 0x20000,
        crc32: 0xda69_d15f,
        sha1: Some("9616207e693bae85705f786cef60b9f6951b5067"),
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
        name: "kr_19.12c",
        len: 0x20000,
        crc32: 0xbfc6_54e9,
        sha1: Some("01b3d92e4dedf55ea3933d387c7ddb9ba2549773"),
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

/// Knights of the Round (Japan 911127, B-Board 91634B-2): MAME `knightsj`, clone of `knights` on the same board (program ROMs only).
pub const KNIGHTSJ_LAYOUT: CpsLayout = CpsLayout {
    id: "knightsj",
    title: "Knights of the Round (Japan 911127, B-Board 91634B-2)",
    parent: Some("knights"),
    board: "CPS-B-21/KR63B",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: KNIGHTSJ_FILES,
};

/// MAME `knightsu` (`ROM_START( knightsu )`): parent files with the clone program ROMs
/// kr_23u.8f.
const KNIGHTSU_FILES: &[RomFileSpec] = &[
    load16_word_swapped!(
        "kr_23u.8f",
        0x252b_c2ba,
        "4f4901c253bd64bbe68ea01994ae663fe2ccd056",
        0x000000
    ),
    load16_word_swapped!(
        "kr_22.7f",
        0xd0b6_71a9,
        "9865472c5fc3f617345e23b5de5a9ba177945b5a",
        0x080000
    ),
    load64_word!(
        "kr-5m.3a",
        0x9e36_c1a4,
        "772daae74e119371dfb76fde9775bda78a8ba125",
        0x000000
    ),
    load64_word!(
        "kr-7m.5a",
        0xc583_2cae,
        "a188cf401cd3a2909b377d3059f14d22ec3b0643",
        0x000002
    ),
    load64_word!(
        "kr-1m.4a",
        0xf095_be2d,
        "0427d1574062f277a9d04440019d5638b05de561",
        0x000004
    ),
    load64_word!(
        "kr-3m.6a",
        0x179d_fd96,
        "b1844e69da7ab13474da569978d5b47deb8eb2be",
        0x000006
    ),
    load64_word!(
        "kr-6m.7a",
        0x1f42_98d2,
        "4b162a7f649b0bcd676f8ca0c5eee9a1250d6452",
        0x200000
    ),
    load64_word!(
        "kr-8m.9a",
        0x37fa_8751,
        "b88b39d1f08621f15a5620095aef998346fa9891",
        0x200002
    ),
    load64_word!(
        "kr-2m.8a",
        0x0200_bc3d,
        "c900b1be2b4e49b951e5c1e3fd1e19d21b82986e",
        0x200004
    ),
    load64_word!(
        "kr-4m.10a",
        0x0bb2_b4e7,
        "983b800925d58e4aeb4e5105f93ed5faf66d009c",
        0x200006
    ),
    RomFileSpec {
        name: "kr_09.11a",
        len: 0x10000,
        crc32: 0x5e44_d9ee,
        sha1: Some("47a7503321be8d52b5c44af838e3bb82ee15a415"),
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
        name: "kr_18.11c",
        len: 0x20000,
        crc32: 0xda69_d15f,
        sha1: Some("9616207e693bae85705f786cef60b9f6951b5067"),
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
        name: "kr_19.12c",
        len: 0x20000,
        crc32: 0xbfc6_54e9,
        sha1: Some("01b3d92e4dedf55ea3933d387c7ddb9ba2549773"),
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

/// Knights of the Round (USA 911127): MAME `knightsu`, clone of `knights` on the same board (program ROMs only).
pub const KNIGHTSU_LAYOUT: CpsLayout = CpsLayout {
    id: "knightsu",
    title: "Knights of the Round (USA 911127)",
    parent: Some("knights"),
    board: "CPS-B-21/KR63B",
    member_scope: CpsArchiveMemberScope::UniqueBasename,
    runtime_profile: RUNTIME_PROFILE,
    regions: REGIONS,
    files: KNIGHTSU_FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_manifest_declares_research_kr63b_board_and_three_player_cabinet() {
        let layout = KNIGHTS_LAYOUT;
        assert_eq!(layout.id, "knights");
        assert_eq!(layout.board, "CPS-B-21/KR63B");
        assert_eq!(layout.member_scope, CpsArchiveMemberScope::UniqueBasename);
        assert_eq!(
            layout.runtime_profile.input,
            CPS1_THREE_PLAYER_TWO_BUTTON_INPUT
        );
        assert_eq!(
            layout.runtime_profile.video,
            CpsVideoProfile::CpsB21Bt4Kr63B
        );
        assert_eq!(
            layout.runtime_profile.protection,
            CpsProtectionProfile::CpsB21Bt4IdentityOnly
        );
        assert!(layout.runtime_profile.is_supported_by_current_core());
    }

    #[test]
    fn parent_manifest_covers_both_graphics_banks() {
        let layout = KNIGHTS_LAYOUT;
        assert_eq!(layout.region(RomRegion::Gfx).unwrap().len, 0x400000);
        assert_eq!(layout.files.len(), 13);
        assert_eq!(layout.files[2].loads[0].target_offset, 0x000000);
        assert_eq!(layout.files[6].loads[0].target_offset, 0x200000);
        assert_eq!(layout.files[9].loads[0].target_offset, 0x200006);
    }
}
