//! Generated from MAME `cps1.cpp` / `cps1_v.cpp` (ROM_START, game config, CPS-B table,
//! PAL mapper and default DIP settings) for the merged-inbox parent set `mtwins`.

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
        name: "che_30.11f",
        len: 0x20000,
        crc32: 0x9a2a2db1,
        sha1: Some("57524e76311afc8ab5d5affa76c85cb1be5a1faf"),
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
        name: "che_35.11h",
        len: 0x20000,
        crc32: 0xa7f96b02,
        sha1: Some("b5fda02e5069f9e1cdafbacf98334510e9af8fcd"),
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
        name: "che_31.12f",
        len: 0x20000,
        crc32: 0xbbff8a99,
        sha1: Some("1f931fad9f43a1494f3b8dbcf910156d5b0bd458"),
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
        name: "che_36.12h",
        len: 0x20000,
        crc32: 0x0fa00c39,
        sha1: Some("6404d91590c5c521c8fe944a0aa7091e35b664ae"),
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
        name: "ck-32m.8h",
        len: 0x80000,
        crc32: 0x9b70bd41,
        sha1: Some("28ec37d9d0ace5b9fd212fdc02e0f13dc280c068"),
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
        name: "ck-5m.7a",
        len: 0x80000,
        crc32: 0x4ec75f15,
        sha1: Some("a4669e3864009b01894406db784116ad5cd2eced"),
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
        name: "ck-7m.9a",
        len: 0x80000,
        crc32: 0xd85d00d6,
        sha1: Some("ca6ddcbfbb0f9ad98dc19f09e879fdac5b62d168"),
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
        name: "ck-1m.3a",
        len: 0x80000,
        crc32: 0xf33ca9d4,
        sha1: Some("480d90ff16f27777cc7d7de6925ed6378b35dc27"),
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
        name: "ck-3m.5a",
        len: 0x80000,
        crc32: 0x0ba2047f,
        sha1: Some("efee13b955c2ded52700025cecbb9fb301098b61"),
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
        name: "ch_09.12b",
        len: 0x10000,
        crc32: 0x4d4255b7,
        sha1: Some("81a76b58043af7252a854b7efc4109957ef0e679"),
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
        name: "ch_18.11c",
        len: 0x20000,
        crc32: 0xf909e8de,
        sha1: Some("2dd5bd4076e7d5ded98b72919f868ea700df2e4f"),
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
    RomFileSpec {
        name: "ch_19.12c",
        len: 0x20000,
        crc32: 0xfc158cf7,
        sha1: Some("294b93d0aea60663ffe96364671552e944a1264b"),
        loads: &[LoadSpan {
            region: RomRegion::Oki,
            source_offset: 0x0,
            target_offset: 0x20000,
            len: 0x20000,
            group: 1,
            stride: 1,
            reverse_group: false,
        }],
    },
];

pub const MTWINS_LAYOUT: CpsLayout = CpsLayout {
    id: "mtwins",
    title: "Mega Twins (World 900619)",
    parent: None,
    board: "CPS-B-14/CK24B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_STANDARD_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_THREE_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::NotPresent,
        protection: CpsProtectionProfile::MameCpsBTable,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB14Ck24B,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xff, 0xdc, 0x9f],
    },
    regions: REGIONS,
    files: FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_manifest_is_complete_and_supported() {
        assert_eq!(MTWINS_LAYOUT.id, "mtwins");
        assert_eq!(MTWINS_LAYOUT.files.len(), 12);
        assert!(MTWINS_LAYOUT.files.iter().all(|file| file.sha1.is_some()));
        assert!(MTWINS_LAYOUT.runtime_profile.is_supported_by_current_core());
        let names: Vec<String> = MTWINS_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("mtwins")
        );
    }
}
