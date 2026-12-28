//! Generated from MAME `cps1.cpp` / `cps1_v.cpp` (ROM_START, game config, CPS-B table,
//! PAL mapper and default DIP settings) for the merged-inbox parent set `megaman`.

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
        len: 0x800000,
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
        name: "rcmu_23b.8f",
        len: 0x80000,
        crc32: 0x1cd33c7a,
        sha1: Some("687fb3b6d660d7350447193f1911c47972e7a020"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x0,
            len: 0x80000,
            group: 2,
            stride: 2,
            reverse_group: true,
        }],
    },
    RomFileSpec {
        name: "rcmu_22b.7f",
        len: 0x80000,
        crc32: 0x708268c4,
        sha1: Some("554e011cad285b95dd1b6aa19be61b2413662a3a"),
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
        name: "rcmu_21a.6f",
        len: 0x80000,
        crc32: 0x4376ea95,
        sha1: Some("7370ceffca513aa9f68a74f6869d561476589200"),
        loads: &[LoadSpan {
            region: RomRegion::Program,
            source_offset: 0x0,
            target_offset: 0x100000,
            len: 0x80000,
            group: 2,
            stride: 2,
            reverse_group: true,
        }],
    },
    RomFileSpec {
        name: "rcm_01.3a",
        len: 0x80000,
        crc32: 0x6ecdf13f,
        sha1: Some("2a8fe06bf5011e3f990f90d9224f91d8631ec0cc"),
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
        name: "rcm_02.4a",
        len: 0x80000,
        crc32: 0x944d4f0f,
        sha1: Some("665dc9a537e9c9b565f6136f939ff5c2861f875f"),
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
        name: "rcm_03.5a",
        len: 0x80000,
        crc32: 0x36f3073c,
        sha1: Some("457d68e63599d06a136e152a9ad60adac1c91edd"),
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
        name: "rcm_04.6a",
        len: 0x80000,
        crc32: 0x54e622ff,
        sha1: Some("36f6297e3d410f041be5e582919478b0d52520ca"),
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
        name: "rcm_05.7a",
        len: 0x80000,
        crc32: 0x5dd131fd,
        sha1: Some("1a7fc8cf38901245d40901996e946e7ad9c0e0c5"),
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
        name: "rcm_06.8a",
        len: 0x80000,
        crc32: 0xf0faf813,
        sha1: Some("adff01c2ecc4c8ce6f8a50cbd07d8f8bb9f48168"),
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
        name: "rcm_07.9a",
        len: 0x80000,
        crc32: 0x826de013,
        sha1: Some("47f36b1d92a487c43c8dadc8293b8e6f40649286"),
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
        name: "rcm_08.10a",
        len: 0x80000,
        crc32: 0xfbff64cf,
        sha1: Some("f0cb531ef195dc1dcd224a208906a62fb5d199a1"),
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
        name: "rcm_10.3c",
        len: 0x80000,
        crc32: 0x4dc8ada9,
        sha1: Some("776c2b3ef24c2b8f390c05a9c6728b14ceec696e"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x400000,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "rcm_11.4c",
        len: 0x80000,
        crc32: 0xf2b9ee06,
        sha1: Some("db315b00d1caed1a8c0f6e0ae726e8fa05b011fa"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x400002,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "rcm_12.5c",
        len: 0x80000,
        crc32: 0xfed5f203,
        sha1: Some("23db14490519b5e2d0bb92ffe6e14540d1999e4b"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x400004,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "rcm_13.6c",
        len: 0x80000,
        crc32: 0x5069d4a9,
        sha1: Some("b832b98be94371af52bd4bb911e18ec57430a7db"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x400006,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "rcm_14.7c",
        len: 0x80000,
        crc32: 0x303be3bd,
        sha1: Some("1e5c3fd71966ea9f457840c40582795b501c323e"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x600000,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "rcm_15.8c",
        len: 0x80000,
        crc32: 0x4f2d372f,
        sha1: Some("db6a94d1f92c1b96e404b38ebcb1eedbec3ae6cc"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x600002,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "rcm_16.9c",
        len: 0x80000,
        crc32: 0x93d97fde,
        sha1: Some("e4be5216f98ad08a9118d629d398be2bd54e2e2a"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x600004,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "rcm_17.10c",
        len: 0x80000,
        crc32: 0x92371042,
        sha1: Some("c55833cbaddcc986edd23c009a3e3c7ff09c2708"),
        loads: &[LoadSpan {
            region: RomRegion::Gfx,
            source_offset: 0x0,
            target_offset: 0x600006,
            len: 0x80000,
            group: 2,
            stride: 8,
            reverse_group: false,
        }],
    },
    RomFileSpec {
        name: "rcm_09.11a",
        len: 0x10000,
        crc32: 0x22ac8f5f,
        sha1: Some("d1441d880f98034645cb4fcecd7bb746bde638af"),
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
        name: "rcm_18.11c",
        len: 0x20000,
        crc32: 0x80f1f8aa,
        sha1: Some("4a5b7b2a6941ad68da7472c63362c7bcd353fa54"),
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
        name: "rcm_19.12c",
        len: 0x20000,
        crc32: 0xf257dbe1,
        sha1: Some("967def6b6f93039dbc46373caabeb3301577be75"),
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

pub const MEGAMAN_LAYOUT: CpsLayout = CpsLayout {
    id: "megaman",
    title: "Mega Man: The Power Battle (CPS1, USA 951006)",
    parent: None,
    board: "CPS-B-21-DEF/RCM63B",
    member_scope: CpsArchiveMemberScope::RootExact,
    runtime_profile: CpsRuntimeProfile {
        clocks: CPS1_12MHZ_CLOCK_PROFILE,
        input: CPS1_TWO_PLAYER_THREE_BUTTON_INPUT,
        audio_board: CpsAudioBoardProfile::Ym2151Msm6295,
        eeprom: CpsEepromProfile::NotPresent,
        protection: CpsProtectionProfile::MameCpsBTable,
        optional_peripherals: CpsOptionalPeripheralProfile::None,
        video: CpsVideoProfile::CpsB21DefRcm63B,
        display_rotation: CpsDisplayRotation::None,
        dip_switches: [0xff, 0xfe, 0xff],
    },
    regions: REGIONS,
    files: FILES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_manifest_is_complete_and_supported() {
        assert_eq!(MEGAMAN_LAYOUT.id, "megaman");
        assert_eq!(MEGAMAN_LAYOUT.files.len(), 22);
        assert!(MEGAMAN_LAYOUT.files.iter().all(|file| file.sha1.is_some()));
        assert!(
            MEGAMAN_LAYOUT
                .runtime_profile
                .is_supported_by_current_core()
        );
        let names: Vec<String> = MEGAMAN_LAYOUT
            .files
            .iter()
            .map(|file| file.name.to_owned())
            .collect();
        assert_eq!(
            crate::romdb::match_layout_inventory(&names).map(|layout| layout.id),
            Some("megaman")
        );
    }
}
