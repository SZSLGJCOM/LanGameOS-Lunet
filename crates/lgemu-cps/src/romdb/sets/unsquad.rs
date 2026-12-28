//! Generated from MAME `cps1.cpp` / `cps1_v.cpp` (ROM_START, game config, CPS-B table,
//! PAL mapper and default DIP settings) for the merged-inbox parent set `unsquad`.

use super::super::{
    CPS1_STANDARD_CLOCK_PROFILE, CPS1_TWO_PLAYER_THREE_BUTTON_INPUT, CpsArchiveMemberScope,
    CpsAudioBoardProfile, CpsDisplayRotation, CpsEepromProfile, CpsLayout,
    CpsOptionalPeripheralProfile, CpsProtectionProfile, CpsRuntimeProfile, CpsVideoProfile,
    LoadSpan, RegionSpec, RomFileSpec, RomRegion,
};

const REGIONS: &[RegionSpec] = &[
    RegionSpec {
        region: RomRegion::Program,
        len: 0x400000,
        fill: 0x0,
    },
    RegionSpec {
        region: RomRegion::Gfx,
        len: 0x200000,
        fill: 0x0,
    },
    RegionSpec {
        region: RomRegion::AudioCpu,
        len: 0x18000,
        fill: 0x0,
    },
    RegionSpec {
        region: RomRegion::Oki,
        len: 0x40000,
        fill: 0x0,
    },
];

const FILES: &[RomFileSpec] = &[
    RomFileSpec {
        name: "aru_30.11f",
        len: 0x20000,
        crc32: 0x24d8f88d,
        sha1: Some("9c39aa1140e92307d6d9c0ca198003282bf78c78"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x0,
            len: 0x20000,
            group: 1,
            stride: 2,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "aru_35.11h",
        len: 0x20000,
        crc32: 0x8b954b59,
        sha1: Some("33114f1417d48f60c6da3e14a094be7c0f0fd979"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x1,
            len: 0x20000,
            group: 1,
            stride: 2,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "aru_31.12f",
        len: 0x20000,
        crc32: 0x33e9694b,
        sha1: Some("90db3052ac2ff859ede8473dd13e0f5be148590c"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x40000,
            len: 0x20000,
            group: 1,
            stride: 2,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "aru_36.12h",
        len: 0x20000,
        crc32: 0x7cc8fb9e,
        sha1: Some("f70118d1a368fd4795d9953c55d283305d1f9630"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x40001,
            len: 0x20000,
            group: 1,
            stride: 2,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "ar-32m.8h",
        len: 0x80000,
        crc32: 0xae1d7fb0,
        sha1: Some("bb51e77574db5e2d807c4ca8e85a5d9661f5d3b3"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x80000,
            len: 0x80000,
            group: 2,
            stride: 2,
            reverse_group: true,
        }],
    },
    RomFileSpec {
        name: "ar-5m.7a",
        len: 0x80000,
        crc32: 0xbf4575d8,
        sha1: Some("1b268e1698be8ff9c16f80f7b9081b6be9f72601"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x0,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "ar-7m.9a",
        len: 0x80000,
        crc32: 0xa02945f4,
        sha1: Some("ff35cdbd6c1e43b16a906f68e416559cb3d5746b"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x2,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "ar-1m.3a",
        len: 0x80000,
        crc32: 0x5965ca8d,
        sha1: Some("49abf80fc012a7f73306139a2871aeac7fd6a3d0"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x4,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "ar-3m.5a",
        len: 0x80000,
        crc32: 0xac6db17d,
        sha1: Some("78eef9ba6a392859f70467f6d7cb5aa91964abed"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x6,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "ar_09.12b",
        len: 0x10000,
        crc32: 0xf3dd1367,
        sha1: Some("09eef72e862ac6b1a5cce5a45938b45bf4e456ad"),
        loads: &[
            LoadSpan {
                region: RomRegion::AudioCpu,
                source_offset: 0x0,
                target_offset: 0x0,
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
        name: "aru_18.11c",
        len: 0x20000,
        crc32: 0x584b43a9,
        sha1: Some("7820815c8c67d484baf2fdad7e55d8c14b98b860"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0x0,
            target_offset: 0x0,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
];

pub const UNSQUAD_LAYOUT: CpsLayout = CpsLayout {
    id: "unsquad",
    title: "U.N. Squadron (USA)",
    parent: None,
    board: "CPS-B-11/AR24B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_STANDARD_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_THREE_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::NotPresent,
        protection: CpsProtectionProfile::MameCpsBTable,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB11Ar24B,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xff, 0xfc, 0x9f],
    },
    regions: REGIONS,
    files: FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_manifest_is_complete_and_supported() {
        assert_eq!(UNSQUAD_LAYOUT.id, "unsquad");
        assert_eq!(UNSQUAD_LAYOUT.files.len(), 11);
        assert!(UNSQUAD_LAYOUT.files.iter().all(|file| file.sha1.is_some()));
        assert!(
            UNSQUAD_LAYOUT
                .runtime_profile
                .is_supported_by_current_core()
        );
        let names: Vec<String> = UNSQUAD_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("unsquad")
        );
    }
}
