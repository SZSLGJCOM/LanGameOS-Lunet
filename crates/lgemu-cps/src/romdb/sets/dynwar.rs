//! Generated from MAME `cps1.cpp` / `cps1_v.cpp` (ROM_START, game config, CPS-B table,
//! PAL mapper and default DIP settings) for the merged-inbox parent set `dynwar`.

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
        len: 0x400000,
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
        name: "30.11f",
        len: 0x20000,
        crc32: 0xf9ec6d68,
        sha1: Some("02912db2b48f77489b0b841c2a5414bfb49b93f4"),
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
        name: "35.11h",
        len: 0x20000,
        crc32: 0xe41fff2f,
        sha1: Some("a960c39c69f97b46d5efcbcd3e2bc652888094c4"),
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
        name: "31.12f",
        len: 0x20000,
        crc32: 0xe3de76ff,
        sha1: Some("fdc552312e10c91dd00bfa72e4e686ac356d2244"),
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
        name: "36.12h",
        len: 0x20000,
        crc32: 0x7a13cfbf,
        sha1: Some("c6b4d775a2e507fdefbb895cc75bb5bdb442218d"),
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
        name: "tkm-9.8h",
        len: 0x80000,
        crc32: 0x93654bcf,
        sha1: Some("c72daeb2a98d350568555059a3225343c219a1d2"),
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
        name: "tkm-5.7a",
        len: 0x80000,
        crc32: 0xf64bb6a0,
        sha1: Some("8c0ae0305704ad876bb1938e46550c68b0de8e8e"),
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
        name: "tkm-8.9a",
        len: 0x80000,
        crc32: 0x21fe6274,
        sha1: Some("f92e509d88d5e264be9c7812966d64ad9ac518e7"),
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
        name: "tkm-6.3a",
        len: 0x80000,
        crc32: 0x0bf228cb,
        sha1: Some("e72957155cb459c4dee50df2e53256f271528964"),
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
        name: "tkm-7.5a",
        len: 0x80000,
        crc32: 0x1255dfb1,
        sha1: Some("c943e3c989d5b20fbe24e38e54ee8ca294b3d182"),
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
        name: "tkm-1.8a",
        len: 0x80000,
        crc32: 0x44f7661e,
        sha1: Some("f29b5ad0c5dfd91a56a4a1084ce578cfe496dd6f"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x200000,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tkm-4.10a",
        len: 0x80000,
        crc32: 0xa54c515d,
        sha1: Some("bfa457cef7e29ae56ee9b10f60e233d82b4efc61"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x200002,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tkm-2.4a",
        len: 0x80000,
        crc32: 0xca5c687c,
        sha1: Some("de47cb5a071ffb3ff408f60d45b79345032232a7"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x200004,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tkm-3.6a",
        len: 0x80000,
        crc32: 0xf9fe6591,
        sha1: Some("260da5f9e305cccd621b8b5b2073c79e161ddeb0"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x200006,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "tke_17.12b",
        len: 0x10000,
        crc32: 0xb3b79d4f,
        sha1: Some("2b960545741d3b9a53ffbf3ed83030392aa02698"),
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
        name: "tke_18.11c",
        len: 0x20000,
        crc32: 0xac6e307d,
        sha1: Some("b490ce625bb7ce0904b0fd121fbfbd5252790f7a"),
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
        name: "tke_19.12c",
        len: 0x20000,
        crc32: 0x068741db,
        sha1: Some("ab48aff639a7ac218b7d5304145e10e92d61fd9f"),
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

pub const DYNWAR_LAYOUT: CpsLayout = CpsLayout {
    id: "dynwar",
    title: "Dynasty Wars (USA, B-Board 89624B-?)",
    parent: None,
    board: "CPS-B-02/TK24B1",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_STANDARD_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_THREE_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::NotPresent,
        protection: CpsProtectionProfile::MameCpsBTable,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB02Tk24b1,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xff, 0xff, 0xff],
    },
    regions: REGIONS,
    files: FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_manifest_is_complete_and_supported() {
        assert_eq!(DYNWAR_LAYOUT.id, "dynwar");
        assert_eq!(DYNWAR_LAYOUT.files.len(), 16);
        assert!(DYNWAR_LAYOUT.files.iter().all(|file| file.sha1.is_some()));
        assert!(DYNWAR_LAYOUT.runtime_profile.is_supported_by_current_core());
        let names: Vec<String> = DYNWAR_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("dynwar")
        );
    }
}
