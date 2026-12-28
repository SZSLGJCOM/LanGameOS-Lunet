//! Generated from MAME `cps1.cpp` / `cps1_v.cpp` (ROM_START, game config, CPS-B table,
//! PAL mapper and default DIP settings) for the merged-inbox parent set `cawing`.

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
        name: "cae_30a.11f",
        len: 0x20000,
        crc32: 0x91fceacd,
        sha1: Some("4845999a96fee829264346ca399fdd64a8408001"),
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
        name: "cae_35a.11h",
        len: 0x20000,
        crc32: 0x3ef03083,
        sha1: Some("297dfc9ec1e0f07d6083bf5efaa0de8d0fb361fa"),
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
        name: "cae_31a.12f",
        len: 0x20000,
        crc32: 0xe5b75caf,
        sha1: Some("4d04220c78620867b7598deea5685bbe88298ae6"),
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
        name: "cae_36a.12h",
        len: 0x20000,
        crc32: 0xc73fd713,
        sha1: Some("fa202c252b2cc5972d42d634c466d89cf8b5d178"),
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
        name: "ca-32m.8h",
        len: 0x80000,
        crc32: 0x0c4837d4,
        sha1: Some("1c61958b43066b59d86eb4bae0b52c3109be4b07"),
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
        name: "ca-5m.7a",
        len: 0x80000,
        crc32: 0x66d4cc37,
        sha1: Some("d355ea64ff29d228dcbfeee72bcf11882bf1cd9d"),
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
        name: "ca-7m.9a",
        len: 0x80000,
        crc32: 0xb6f896f2,
        sha1: Some("bdb6820b81fbce77d7eacb01777af7c380490402"),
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
        name: "ca-1m.3a",
        len: 0x80000,
        crc32: 0x4d0620fd,
        sha1: Some("5f62cd551b6a230edefd81fa60c10c84186ca804"),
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
        name: "ca-3m.5a",
        len: 0x80000,
        crc32: 0x0b0341c3,
        sha1: Some("c31f0e78f49d94ea9dea20eb0cbd98a6c613bcbf"),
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
        name: "ca_9.12b",
        len: 0x10000,
        crc32: 0x96fe7485,
        sha1: Some("10466889dfc6bc8afd3075385e241a16372efbeb"),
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
        name: "ca_18.11c",
        len: 0x20000,
        crc32: 0x4a613a2c,
        sha1: Some("06e10644fc60925b85d2ca0888c9fa057bfe996a"),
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
        name: "ca_19.12c",
        len: 0x20000,
        crc32: 0x74584493,
        sha1: Some("5cfb15f1b9729323707972646313aee8ab3ac4eb"),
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

pub const CAWING_LAYOUT: CpsLayout = CpsLayout {
    id: "cawing",
    title: "Carrier Air Wing (World 901012)",
    parent: None,
    board: "CPS-B-16/CA24B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_STANDARD_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_THREE_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::NotPresent,
        protection: CpsProtectionProfile::MameCpsBTable,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB16Ca24B,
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
        assert_eq!(CAWING_LAYOUT.id, "cawing");
        assert_eq!(CAWING_LAYOUT.files.len(), 12);
        assert!(CAWING_LAYOUT.files.iter().all(|file| file.sha1.is_some()));
        assert!(CAWING_LAYOUT.runtime_profile.is_supported_by_current_core());
        let names: Vec<String> = CAWING_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("cawing")
        );
    }
}
