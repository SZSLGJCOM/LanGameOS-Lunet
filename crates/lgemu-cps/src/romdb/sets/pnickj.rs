//! Generated from MAME `cps1.cpp` / `cps1_v.cpp` (ROM_START, game config, CPS-B table,
//! PAL mapper and default DIP settings) for the merged-inbox parent set `pnickj`.

use super::super::{
    CPS1_12MHZ_CLOCK_PROFILE, CPS1_TWO_PLAYER_THREE_BUTTON_INPUT, CpsArchiveMemberScope,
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
        name: "pnij_36.12f",
        len: 0x20000,
        crc32: 0x2d4ffb2b,
        sha1: Some("6e49cf89a36834fd1de8b4b860fe66f3d7d67a84"),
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
        name: "pnij_42.12h",
        len: 0x20000,
        crc32: 0xc085dfaf,
        sha1: Some("a31ededc3413ec4f3f5e3a1fb615b60c6197f4a5"),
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
        name: "pnij_09.4b",
        len: 0x20000,
        crc32: 0x48177b0a,
        sha1: Some("eba5de6cd9bb0c4ad76a13bddc9cdeb2e4380122"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x0,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_01.4a",
        len: 0x20000,
        crc32: 0x01a0f311,
        sha1: Some("9bcd8716f90ccd410543ffcdc5c2916077b8d4c3"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x1,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_13.9b",
        len: 0x20000,
        crc32: 0x406451b0,
        sha1: Some("5a7a7fecba7de8b8cf4a284b2ae7adae901623f6"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x2,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_05.9a",
        len: 0x20000,
        crc32: 0x8c515dc0,
        sha1: Some("aa1e13cf9e7cf0458bb5c4332b1ea73034f9a874"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x3,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_26.5e",
        len: 0x20000,
        crc32: 0xe2af981e,
        sha1: Some("3c2b28b4a4d457aa94a760dfca0181a9f050c319"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x4,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_18.5c",
        len: 0x20000,
        crc32: 0xf17a0e56,
        sha1: Some("7c89aca230f176e12f995892f9d1bce22c57fbdf"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x5,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_38.8h",
        len: 0x20000,
        crc32: 0xeb75bd8c,
        sha1: Some("2129460e06eb64019fc5f7eab6334ff43229b995"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x6,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_32.8f",
        len: 0x20000,
        crc32: 0x84560bef,
        sha1: Some("9e94ae434b50ecf82781080e11d0c4741e992d0d"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x7,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_10.5b",
        len: 0x20000,
        crc32: 0xc2acc171,
        sha1: Some("7c86db3f2acca1252d403c5f12c871d0357fa109"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100000,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_02.5a",
        len: 0x20000,
        crc32: 0x0e21fc33,
        sha1: Some("c4a29d45c4257c8871038d3c9b13140e874db0c1"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100001,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_14.10b",
        len: 0x20000,
        crc32: 0x7fe59b19,
        sha1: Some("a273b8b8fbfd5d31d25479a9ede09ce35e1cc873"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100002,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_06.10a",
        len: 0x20000,
        crc32: 0x79f4bfe3,
        sha1: Some("bc17cc1c8535e3d202588893713926b6c06f92fd"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100003,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_27.7e",
        len: 0x20000,
        crc32: 0x83d5cb0e,
        sha1: Some("44c93fa5eedcafc8dc6d88ee827c6cadc9c671f0"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100004,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_19.7c",
        len: 0x20000,
        crc32: 0xaf08b230,
        sha1: Some("a3b5b3013012efa1860699648518f8d8031c5f30"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100005,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_39.9h",
        len: 0x20000,
        crc32: 0x70fbe579,
        sha1: Some("b5b7ed5588ecd884b20dd50bfc5385a9af03c5d8"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100006,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_33.9f",
        len: 0x20000,
        crc32: 0x3ed2c680,
        sha1: Some("0afe84d8d89f8d45afc79f6172337e622e29a8a2"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x100007,
            len: 0x20000,
            group: 1,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "pnij_17.13b",
        len: 0x10000,
        crc32: 0xe86f787a,
        sha1: Some("de04cbe89c655faf04afe169bfd9913049ccc4a8"),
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
        name: "pnij_24.12c",
        len: 0x20000,
        crc32: 0x5092257d,
        sha1: Some("95dc9d10940653b2fb37baf5c1ed27145b02104e"),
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
        name: "pnij_25.13c",
        len: 0x20000,
        crc32: 0x22109aaa,
        sha1: Some("cf21e75674d81b2daae2083d02f9f4b6e52722c6"),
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

pub const PNICKJ_LAYOUT: CpsLayout = CpsLayout {
    id: "pnickj",
    title: "Pnickies (Japan 940608)",
    parent: None,
    board: "CPS-B-21-DEF/PKB10B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_12MHZ_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_THREE_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::NotPresent,
        protection: CpsProtectionProfile::MameCpsBTable,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB21DefPkb10B,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xff, 0xfc, 0xdf],
    },
    regions: REGIONS,
    files: FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_manifest_is_complete_and_supported() {
        assert_eq!(PNICKJ_LAYOUT.id, "pnickj");
        assert_eq!(PNICKJ_LAYOUT.files.len(), 21);
        assert!(PNICKJ_LAYOUT.files.iter().all(|file| file.sha1.is_some()));
        assert!(PNICKJ_LAYOUT.runtime_profile.is_supported_by_current_core());
        let names: Vec<String> = PNICKJ_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("pnickj")
        );
    }
}
