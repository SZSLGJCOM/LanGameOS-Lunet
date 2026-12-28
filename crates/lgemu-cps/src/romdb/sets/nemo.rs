//! Generated from MAME `cps1.cpp` / `cps1_v.cpp` (ROM_START, game config, CPS-B table,
//! PAL mapper and default DIP settings) for the merged-inbox parent set `nemo`.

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
        name: "nme_30a.11f",
        len: 0x20000,
        crc32: 0xd2c03e56,
        sha1: Some("df468e3b5deba01a6825b742f1cc87bfb26c1981"),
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
        name: "nme_35a.11h",
        len: 0x20000,
        crc32: 0x5fd31661,
        sha1: Some("12f92a7255e8cae6975452db956670cf72d51768"),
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
        name: "nme_31a.12f",
        len: 0x20000,
        crc32: 0xb2bd4f6f,
        sha1: Some("82a59b5f36cb4c23dca05297e2a643842fc12609"),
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
        name: "nme_36a.12h",
        len: 0x20000,
        crc32: 0xee9450e3,
        sha1: Some("a5454268ef58533e71fe07167b4c3fd263363f77"),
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
        name: "nm-32m.8h",
        len: 0x80000,
        crc32: 0xd6d1add3,
        sha1: Some("61c3013d322dbb7622cca032adcd020ba318e885"),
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
        name: "nm-5m.7a",
        len: 0x80000,
        crc32: 0x487b8747,
        sha1: Some("f14339b02b8f7ec2002632349e88fed4afc30050"),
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
        name: "nm-7m.9a",
        len: 0x80000,
        crc32: 0x203dc8c6,
        sha1: Some("d52577500e822b89904d1510d559f8575c2aaa78"),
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
        name: "nm-1m.3a",
        len: 0x80000,
        crc32: 0x9e878024,
        sha1: Some("9a5ce3a6a7952a8954d0709b9473db9253793d70"),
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
        name: "nm-3m.5a",
        len: 0x80000,
        crc32: 0xbb01e6b6,
        sha1: Some("3883e28f721d0278b2f4f877a804e95ee14f53e4"),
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
        name: "nme_09.12b",
        len: 0x10000,
        crc32: 0x0f4b0581,
        sha1: Some("2e5a2885149c632abfaf4292a1bf032c13c8da6c"),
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
        name: "nme_18.11c",
        len: 0x20000,
        crc32: 0xbab333d4,
        sha1: Some("c1d0fb61ec46f17eb7edf69e1ad5ac91b5d51daa"),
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
        name: "nme_19.12c",
        len: 0x20000,
        crc32: 0x2650a0a8,
        sha1: Some("e9e8cc1b27a2cb3e87124061fabcf42982f0611f"),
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

pub const NEMO_LAYOUT: CpsLayout = CpsLayout {
    id: "nemo",
    title: "Nemo (World 901130)",
    parent: None,
    board: "CPS-B-15/NM24B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_STANDARD_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_THREE_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::NotPresent,
        protection: CpsProtectionProfile::MameCpsBTable,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB15Nm24B,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xff, 0xfc, 0x9f],
    },
    regions: REGIONS,
    files: FILES,
};

/// MAME `nemor1` (`ROM_START( nemor1 )`): parent files with the clone program ROMs
/// nme_30.11f, nme_35.11h, nme_31.12f, nme_36.12h.
const NEMOR1_FILES: &[RomFileSpec] = &[
    RomFileSpec {
        name: "nme_30.11f",
        len: 0x20000,
        crc32: 0x71b333db,
        sha1: Some("8bd8b62d8fef2ad9d2788ccf46e89da953e5817c"),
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
        name: "nme_35.11h",
        len: 0x20000,
        crc32: 0xd153bc18,
        sha1: Some("2b4a9a50081d403a6485b7311e179a31b659b74d"),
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
        name: "nme_31.12f",
        len: 0x20000,
        crc32: 0x7e83dbd2,
        sha1: Some("d4c7e3786faab4dd9ded3c1a8f6fea114d423e64"),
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
        name: "nme_36.12h",
        len: 0x20000,
        crc32: 0x6aeeec81,
        sha1: Some("d7dce52d0f2225d844d852d2c3e81a48cb53a43d"),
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
        name: "nm-32m.8h",
        len: 0x80000,
        crc32: 0xd6d1add3,
        sha1: Some("61c3013d322dbb7622cca032adcd020ba318e885"),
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
        name: "nm-5m.7a",
        len: 0x80000,
        crc32: 0x487b8747,
        sha1: Some("f14339b02b8f7ec2002632349e88fed4afc30050"),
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
        name: "nm-7m.9a",
        len: 0x80000,
        crc32: 0x203dc8c6,
        sha1: Some("d52577500e822b89904d1510d559f8575c2aaa78"),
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
        name: "nm-1m.3a",
        len: 0x80000,
        crc32: 0x9e878024,
        sha1: Some("9a5ce3a6a7952a8954d0709b9473db9253793d70"),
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
        name: "nm-3m.5a",
        len: 0x80000,
        crc32: 0xbb01e6b6,
        sha1: Some("3883e28f721d0278b2f4f877a804e95ee14f53e4"),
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
        name: "nme_09.12b",
        len: 0x10000,
        crc32: 0x0f4b0581,
        sha1: Some("2e5a2885149c632abfaf4292a1bf032c13c8da6c"),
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
        name: "nme_18.11c",
        len: 0x20000,
        crc32: 0xbab333d4,
        sha1: Some("c1d0fb61ec46f17eb7edf69e1ad5ac91b5d51daa"),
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
        name: "nme_19.12c",
        len: 0x20000,
        crc32: 0x2650a0a8,
        sha1: Some("e9e8cc1b27a2cb3e87124061fabcf42982f0611f"),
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

/// Nemo (World 901109): MAME `nemor1`, clone of `nemo` on the same board (program ROMs only).
pub const NEMOR1_LAYOUT: CpsLayout = CpsLayout {
    id: "nemor1",
    title: "Nemo (World 901109)",
    parent: Some("nemo"),
    board: "CPS-B-15/NM24B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_STANDARD_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_THREE_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::NotPresent,
        protection: CpsProtectionProfile::MameCpsBTable,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB15Nm24B,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xff, 0xfc, 0x9f],
    },
    regions: REGIONS,
    files: NEMOR1_FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_manifest_is_complete_and_supported() {
        assert_eq!(NEMO_LAYOUT.id, "nemo");
        assert_eq!(NEMO_LAYOUT.files.len(), 12);
        assert!(NEMO_LAYOUT.files.iter().all(|file| file.sha1.is_some()));
        assert!(NEMO_LAYOUT.runtime_profile.is_supported_by_current_core());
        let names: Vec<String> = NEMO_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("nemo")
        );
    }
}
